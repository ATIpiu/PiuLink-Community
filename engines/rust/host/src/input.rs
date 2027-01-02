#[cfg(test)]
use crate::input_arbiter::InputArbiter;
use crate::{
    input_arbiter::{self, LeaseDecision},
    input_batch, keyboard, media_crypto, native_pointer,
    pointer_geometry::Viewport,
    pointer_packet,
};
use anyhow::Result;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[path = "key_state.rs"]
mod key_state;
#[path = "key_scan.rs"]
mod key_scan;
#[path = "input_policy.rs"]
mod policy;
#[path = "input_mouse_buttons.rs"]
mod mouse_buttons;
#[path = "input_uipi.rs"]
mod input_uipi;
#[path = "dxgi_sdr/thread_desktop.rs"]
mod thread_desktop;
use policy::{HORIZONTAL_WHEEL, VERTICAL_WHEEL};

struct InputDesktop {
    binding: thread_desktop::Binding,
    secure_desktop: bool,
    last_probe: Option<Instant>,
}

impl Default for InputDesktop {
    fn default() -> Self {
        Self {
            binding: thread_desktop::Binding::new(),
            secure_desktop: false,
            last_probe: None,
        }
    }
}

impl InputDesktop {
    const PROBE_INTERVAL: Duration = Duration::from_millis(80);

    fn sync_now(&mut self) -> thread_desktop::SyncStatus {
        let status = self
            .binding
            .sync_input_with_access(thread_desktop::INPUT_DESKTOP_ACCESS);
        self.secure_desktop =
            status == thread_desktop::SyncStatus::AccessDenied || crate::media::session_locked();
        self.last_probe = Some(Instant::now());
        status
    }

    fn probe_if_due(&mut self) {
        if !crate::secure_input_client::configured() {
            return;
        }
        let now = Instant::now();
        if self
            .last_probe
            .is_none_or(|previous| now.saturating_duration_since(previous) >= Self::PROBE_INTERVAL)
        {
            let _ = self.sync_now();
        }
    }

    fn follow_input(&mut self) -> bool {
        matches!(self.sync_now(), thread_desktop::SyncStatus::Switched)
    }

    fn is_secure(&self) -> bool {
        self.secure_desktop
    }
}

#[derive(Default)]
struct Sequences {
    newest: u32,
    seen: BTreeSet<u32>,
}
impl Sequences {
    fn accept(&mut self, seq: u32) -> bool {
        // ENet orders individual channels; mouse and keyboard can overtake one another.
        const WINDOW: u32 = 1024;
        if self.newest.saturating_sub(seq) >= WINDOW {
            return false;
        }
        if seq > self.newest {
            self.newest = seq;
            let cutoff = seq.saturating_sub(WINDOW - 1);
            while self.seen.first().is_some_and(|n| *n < cutoff) {
                self.seen.pop_first();
            }
        }
        self.seen.insert(seq)
    }
}

#[derive(Clone, Copy, Debug)]
struct PendingInput {
    bytes: [u8; 36],
    len: u8,
}

impl PendingInput {
    fn from_slice(src: &[u8]) -> Self {
        let mut bytes = [0u8; 36];
        bytes[..src.len()].copy_from_slice(src);
        Self {
            bytes,
            len: src.len() as u8,
        }
    }
    fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }
    fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.bytes[..self.len as usize]
    }
}

impl PartialEq<[u8]> for PendingInput {
    fn eq(&self, other: &[u8]) -> bool {
        self.as_slice() == other
    }
}

impl PartialEq for PendingInput {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for PendingInput {}

#[derive(Clone)]
struct UnicodeCancelHandle {
    shared: std::sync::Arc<(std::sync::Mutex<UnicodeQueueState>, std::sync::Condvar)>,
    pending: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl UnicodeCancelHandle {
    fn cancel_pending(&self) -> (Vec<key_state::Stroke>, Vec<u8>) {
        cancel_unicode_queue(&self.shared, &self.pending)
    }
}

#[derive(Default)]
struct SessionHeldSnapshot {
    keys: Vec<key_state::Stroke>,
    buttons: Vec<u8>,
    secure_touch: bool,
    revoked: bool,
    pacer_cancel: Option<UnicodeCancelHandle>,
}

fn session_held_registry() -> &'static Mutex<HashMap<u64, Arc<Mutex<SessionHeldSnapshot>>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<u64, Arc<Mutex<SessionHeldSnapshot>>>>> =
        OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

pub struct SessionInput {
    session_id: u64,
    is_primary: bool,
    kbm_allowed: bool,
    held_snapshot: Arc<Mutex<SessionHeldSnapshot>>,
    replay: Sequences,
    pending: VecDeque<PendingInput>,
    policy: policy::Policy,
    keys: key_state::Keyboard,
    display_shortcut: Option<usize>,
    cursor_toggled: bool,
    buttons: mouse_buttons::MouseButtons,
    target: Option<PointerTarget>,
    absolute: Option<([i32; 2], [i32; 2])>,
    absolute_position_pending: bool,
    relative_pointer: bool,
    /// Anchor (`host_pixel`, `client_extent`) used to convert absolute mouse packets (`magic = 5`)
    /// into smooth relative `MOUSEEVENTF_MOVE` deltas whenever a foreground 3D game (such as
    /// Wuthering Waves / 鸣潮) hides the cursor, preventing `MOUSEEVENTF_ABSOLUTE` from
    /// snapping the game camera straight up and spinning wildly.
    locked_abs_anchor: Option<([i32; 2], [i32; 2])>,
    pointers: Option<native_pointer::Pointers>,
    secure_touch_id: Option<u32>,
    last_control_packet_at: Option<Instant>,
    needs_recovery: bool,
    last_rejection: Option<Instant>,
    desktop: InputDesktop,
    uipi_probe: input_uipi::UipiTargetProbe,
    uipi_diagnostics: input_uipi::UipiDiagnosticTracker,
    unicode_pacer: UnicodePacer,
    #[cfg(test)]
    test_inject: Option<fn(&[INPUT]) -> Result<usize>>,
    #[cfg(test)]
    test_arbiter: Option<Arc<Mutex<InputArbiter>>>,
    pub gamepads: crate::gamepad::Gamepads,
}

impl Default for SessionInput {
    fn default() -> Self {
        let session_id = input_arbiter::next_session_id();
        let held_snapshot = Arc::new(Mutex::new(SessionHeldSnapshot::default()));
        if let Ok(mut reg) = session_held_registry().lock() {
            reg.insert(session_id, Arc::clone(&held_snapshot));
        }
        Self {
            session_id,
            is_primary: true,
            kbm_allowed: true,
            held_snapshot,
            replay: Sequences::default(),
            pending: VecDeque::new(),
            policy: policy::Policy::default(),
            keys: key_state::Keyboard::default(),
            display_shortcut: None,
            cursor_toggled: false,
            buttons: mouse_buttons::MouseButtons::default(),
            target: None,
            absolute: None,
            absolute_position_pending: false,
            relative_pointer: false,
            locked_abs_anchor: None,
            pointers: None,
            secure_touch_id: None,
            last_control_packet_at: None,
            needs_recovery: false,
            last_rejection: None,
            desktop: InputDesktop::default(),
            uipi_probe: input_uipi::UipiTargetProbe::default(),
            uipi_diagnostics: input_uipi::UipiDiagnosticTracker::default(),
            unicode_pacer: UnicodePacer::default(),
            #[cfg(test)]
            test_inject: None,
            #[cfg(test)]
            test_arbiter: Some(Arc::new(Mutex::new(InputArbiter::default()))),
            gamepads: crate::gamepad::Gamepads::default(),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Settings {
    gamepads: crate::gamepad::Settings,
    native_pointer: bool,
    controls: policy::Settings,
    keyboard: key_state::Settings,
    pub(crate) is_primary: bool,
}

impl Settings {
    pub fn read(config: &str) -> Self {
        use crate::engine_config::enabled;
        let mouse = enabled(config, "mouse");
        Self {
            gamepads: crate::gamepad::Settings::read(config),
            native_pointer: enabled(config, "native_pen_touch")
                && mouse
                && native_pointer::available(),
            controls: policy::Settings {
                keyboard: enabled(config, "keyboard"),
                mouse,
                high_resolution_scrolling: enabled(config, "high_resolution_scrolling"),
            },
            keyboard: key_state::Settings::read(config),
            is_primary: true,
        }
    }

    pub fn client_gamepad_modes(self) -> &'static str {
        self.gamepads.client_modes()
    }

    pub fn with_client_gamepad(mut self, declared: Option<&str>) -> Self {
        self.gamepads = self.gamepads.for_client(declared);
        self
    }

    pub fn feature_flags(self) -> u8 {
        self.gamepads.feature_flags() | u8::from(self.native_pointer)
    }
}

#[derive(PartialEq, Eq)]
pub struct PointerTarget {
    pub monitor: usize,
    pub video: [u32; 2],
}

fn convert_locked_absolute_pixel(
    anchor: &mut Option<([i32; 2], [i32; 2])>,
    host_px: [i32; 2],
    extent: [i32; 2],
) -> Option<[i32; 2]> {
    let delta = match *anchor {
        Some((prev_px, prev_extent)) if prev_extent == extent => {
            let dx = host_px[0] - prev_px[0];
            let dy = host_px[1] - prev_px[1];
            (dx != 0 || dy != 0).then_some([dx, dy])
        }
        _ => None,
    };
    *anchor = Some((host_px, extent));
    delta
}

impl PointerTarget {
    fn with_viewport<T>(&self, f: impl FnOnce(Option<Viewport>) -> T) -> T {
        self.with_screen_viewport(|v| f(v.map(|(viewport, _)| viewport)))
    }

    fn with_screen_viewport<T>(&self, f: impl FnOnce(Option<(Viewport, [i32; 2])>) -> T) -> T {
        use windows_sys::Win32::{
            Graphics::Gdi::{GetMonitorInfoW, MONITORINFO},
            UI::{
                HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
                WindowsAndMessaging::{
                    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
                    SM_YVIRTUALSCREEN,
                },
            },
        };
        // SendInput also interprets VIRTUALDESK coordinates using the caller's
        // DPI context. Keep the physical geometry and delivery in the same scope.
        unsafe {
            let previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            if previous.is_null() {
                return f(None);
            }
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let found = GetMonitorInfoW(self.monitor as _, &mut info);
            let r = info.rcMonitor;
            let virtual_origin = [
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
            ];
            let viewport = Viewport {
                origin: [r.left - virtual_origin[0], r.top - virtual_origin[1]],
                display: [r.right - r.left, r.bottom - r.top],
                desktop: [
                    GetSystemMetrics(SM_CXVIRTUALSCREEN),
                    GetSystemMetrics(SM_CYVIRTUALSCREEN),
                ],
                video: self.video,
            };
            let result = f((found != 0).then_some((viewport, virtual_origin)));
            SetThreadDpiAwarenessContext(previous);
            result
        }
    }

    fn absolute_event(&self, point: [i32; 2], extent: [i32; 2]) -> Result<INPUT> {
        self.with_viewport(|viewport| match viewport.and_then(|v| v.absolute(point, extent)) {
            Some([x, y]) => Ok(mouse(
                MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_MOVE | MOUSEEVENTF_VIRTUALDESK,
                x,
                y,
                0,
            )),
            None => Err(InputRejected.into()),
        })
    }

    fn host_pixel(&self, point: [i32; 2], extent: [i32; 2]) -> Option<[i32; 2]> {
        if extent.iter().any(|&value| value <= 0) {
            return None;
        }
        self.with_viewport(|viewport| {
            let v = viewport?;
            let nx = (point[0].clamp(0, extent[0]) as f32) / (extent[0] as f32);
            let ny = (point[1].clamp(0, extent[1]) as f32) / (extent[1] as f32);
            v.pointer_pixel([nx, ny])
        })
    }

    fn send_absolute(&self, point: [i32; 2], extent: [i32; 2]) -> Result<()> {
        self.send_absolute_with(point, extent, inject)
    }

    fn send_absolute_with(
        &self,
        point: [i32; 2],
        extent: [i32; 2],
        inject_fn: fn(&[INPUT]) -> Result<usize>,
    ) -> Result<()> {
        self.with_viewport(|viewport| match viewport.and_then(|v| v.absolute(point, extent)) {
            Some([x, y]) => send_with(
                mouse(
                    MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_MOVE | MOUSEEVENTF_VIRTUALDESK,
                    x,
                    y,
                    0,
                ),
                inject_fn,
            ),
            None => Err(InputRejected.into()),
        })
    }

    fn warp_cursor_into_monitor_if_outside(&self, switched_monitor: bool) {
        #[cfg(test)]
        {
            let _ = switched_monitor;
        }
        #[cfg(not(test))]
        {
            if self.monitor == 0 {
                return;
            }
            use windows_sys::Win32::{
                Foundation::POINT,
                Graphics::Gdi::{GetMonitorInfoW, MONITORINFO},
                UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos, MONITORINFOF_PRIMARY},
            };
            with_per_monitor_dpi(|| unsafe {
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(self.monitor as _, &mut info) == 0 {
                    return;
                }
                let is_secondary = (info.dwFlags & MONITORINFOF_PRIMARY) == 0;
                if !switched_monitor && !is_secondary {
                    return;
                }
                let mut cursor = POINT::default();
                if GetCursorPos(&mut cursor) == 0 {
                    return;
                }
                let rc = info.rcMonitor;
                let inside = cursor.x >= rc.left
                    && cursor.x < rc.right
                    && cursor.y >= rc.top
                    && cursor.y < rc.bottom;
                if !inside {
                    let cx = rc.left + (rc.right - rc.left) / 2;
                    let cy = rc.top + (rc.bottom - rc.top) / 2;
                    let _ = SetCursorPos(cx, cy);
                }
            });
        }
    }
}

fn with_per_monitor_dpi<T>(f: impl FnOnce() -> T) -> T {
    use windows_sys::Win32::UI::HiDpi::{
        SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    unsafe {
        let previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let result = f();
        if !previous.is_null() {
            SetThreadDpiAwarenessContext(previous);
        }
        result
    }
}
fn keyboard_input(code: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(code),
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}
fn key(code: u8, up: bool, stroke: key_state::Stroke) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS::default();
    if key_scan::extended(code) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    let scan = key_scan::scan_code(
        code,
        stroke.packet_flags,
        stroke.always_send_scancodes,
        |code| unsafe { MapVirtualKeyW(u32::from(code), MAPVK_VK_TO_VSC) as u16 },
    );
    if scan != 0 {
        keyboard_input(0, scan, flags | KEYEVENTF_SCANCODE)
    } else {
        keyboard_input(u16::from(code), 0, flags)
    }
}
fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}
fn button(code: u8, up: bool) -> Option<INPUT> {
    let (down, release, data) = match code {
        1 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
        2 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
        3 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
        4 | 5 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, u32::from(code) - 3),
        _ => return None,
    };
    Some(mouse(if up { release } else { down }, 0, 0, data))
}
fn send_button(code: u8, released: bool) -> Result<()> {
    send_button_with(code, released, inject)
}
fn send_button_with(
    code: u8,
    released: bool,
    inject_fn: fn(&[INPUT]) -> Result<usize>,
) -> Result<()> {
    button(code, released).map_or(Ok(()), |ev| send_with(ev, inject_fn))
}
#[derive(Debug)]
struct InputRejected;

impl std::fmt::Display for InputRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Windows rejected remote keyboard or mouse input")
    }
}

impl std::error::Error for InputRejected {}

#[cfg(test)]
thread_local! {
    static REJECT_INPUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

thread_local! {
    static PREFER_SECURE_BROKER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn with_broker_preference<T>(prefer: bool, f: impl FnOnce() -> T) -> T {
    let previous = PREFER_SECURE_BROKER.replace(prefer);
    let result = f();
    PREFER_SECURE_BROKER.set(previous);
    result
}

fn inject(events: &[INPUT]) -> Result<usize> {
    #[cfg(test)]
    if REJECT_INPUT.get() {
        return Ok(0);
    }
    if PREFER_SECURE_BROKER.get() && crate::secure_input_client::configured() {
        if let Some(delivered) = crate::secure_input_client::inject_events(events)? {
            return Ok(delivered);
        }
    }
    let delivered = unsafe { SendInput(events, size_of::<INPUT>() as i32) as usize };
    if delivered < events.len() && crate::secure_input_client::configured() {
        if let Some(extra) = crate::secure_input_client::inject_events(&events[delivered..])? {
            return Ok(delivered + extra);
        }
    }
    Ok(delivered)
}

fn send(event: INPUT) -> Result<()> {
    send_with(event, inject)
}

fn send_with(event: INPUT, inject_fn: fn(&[INPUT]) -> Result<usize>) -> Result<()> {
    if inject_fn(&[event])? == 1 {
        Ok(())
    } else {
        Err(InputRejected.into())
    }
}

fn send_keyboard_with(
    stroke: key_state::Stroke,
    inject_fn: fn(&[INPUT]) -> Result<usize>,
) -> Result<()> {
    let main = key(stroke.code, stroke.release, stroke);
    if stroke.synthetic == 0 {
        return send_with(main, inject_fn);
    }
    // Submit one group so another input source cannot interleave modifier changes.
    let mut events = [INPUT::default(); 7];
    let count = stroke.synthetic.count_ones() as usize;
    events[count] = main;
    for (i, (_, code)) in key_state::MODIFIERS
        .into_iter()
        .filter(|(bit, _)| stroke.synthetic & bit != 0)
        .enumerate()
    {
        events[i] = key(code, false, stroke);
        events[count + 1 + i] = key(code, true, stroke);
    }
    let batch = &events[..count * 2 + 1];
    let delivered = inject_fn(batch)?;
    if delivered != batch.len() {
        for i in 0..count.min(delivered) {
            let release = count + 1 + i;
            if release >= delivered {
                let _ = send_with(events[release], inject_fn);
            }
        }
        if delivered > count {
            let _ = send_with(key(stroke.code, true, stroke), inject_fn);
        }
        return Err(InputRejected.into());
    }
    Ok(())
}

fn is_password_focus() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetGUIThreadInfo, GetWindowLongW, GUITHREADINFO, GWL_STYLE,
    };
    const ES_PASSWORD: i32 = 0x0020;
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetGUIThreadInfo(0, &mut info) } == 0 || info.hwndFocus.is_null() {
        return false;
    }
    let style = unsafe { GetWindowLongW(info.hwndFocus, GWL_STYLE) };
    (style & ES_PASSWORD) != 0
}

pub(crate) const VK_CAPITAL_CODE: u8 = 0x14;

pub(crate) fn is_caps_lock_on() -> bool {
    unsafe { (GetKeyState(i32::from(VK_CAPITAL.0)) & 1) != 0 }
}

fn ascii_char_events(ch: char) -> Option<Vec<INPUT>> {
    ascii_char_events_with_caps_lock(ch, is_caps_lock_on())
}

fn ascii_char_events_with_caps_lock(ch: char, caps_lock_on: bool) -> Option<Vec<INPUT>> {
    let (vk, base_shift) = match ch {
        '\r' | '\n' => (0x0Du8, false),
        '\t' => (0x09u8, false),
        ' '..='~' => {
            let mapped = unsafe { VkKeyScanW(ch as u16) };
            if mapped == -1 {
                return None;
            }
            let vk = (mapped & 0xFF) as u8;
            let shift_state = (mapped >> 8) & 0xFF;
            if shift_state != 0 && shift_state != 1 {
                return None;
            }
            (vk, shift_state == 1)
        }
        _ => return None,
    };
    let need_shift = if ch.is_ascii_alphabetic() {
        base_shift ^ caps_lock_on
    } else {
        base_shift
    };
    let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) as u16 };
    let mut flags = KEYBD_EVENT_FLAGS::default();
    if key_scan::extended(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let make_key = |up: bool| {
        let f = if up { flags | KEYEVENTF_KEYUP } else { flags };
        if scan != 0 {
            keyboard_input(0, scan, f | KEYEVENTF_SCANCODE)
        } else {
            keyboard_input(u16::from(vk), 0, f)
        }
    };
    let mut events = Vec::with_capacity(if need_shift { 4 } else { 2 });
    if need_shift {
        let shift_scan = unsafe { MapVirtualKeyW(0xA0, MAPVK_VK_TO_VSC) as u16 };
        let shift_down = if shift_scan != 0 {
            keyboard_input(0, shift_scan, KEYEVENTF_SCANCODE)
        } else {
            keyboard_input(0xA0, 0, KEYBD_EVENT_FLAGS::default())
        };
        let shift_up = if shift_scan != 0 {
            keyboard_input(0, shift_scan, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP)
        } else {
            keyboard_input(0xA0, 0, KEYEVENTF_KEYUP)
        };
        events.push(shift_down);
        events.push(make_key(false));
        events.push(make_key(true));
        events.push(shift_up);
    } else {
        events.push(make_key(false));
        events.push(make_key(true));
    }
    Some(events)
}

fn send_unicode_char(ch: char, inject: fn(&[INPUT]) -> Result<usize>) -> Result<()> {
    let events: Vec<_> = crate::unicode_input::char_events(ch)
        .map(|(unit, up)| {
            let flags = if up {
                KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
            } else {
                KEYEVENTF_UNICODE
            };
            keyboard_input(0, unit, flags)
        })
        .collect();
    submit_unicode(&events, inject)
}

fn send_unicode_single(
    ch: char,
    prefer_scancode: bool,
    inject: fn(&[INPUT]) -> Result<usize>,
) -> Result<()> {
    if prefer_scancode {
        if let Some(events) = ascii_char_events(ch) {
            let delivered = inject(&events)?;
            if delivered != events.len() {
                if events.len() == 4 && delivered > 0 && delivered < 4 {
                    let release = if delivered == 2 {
                        &events[2..4]
                    } else {
                        &events[3..4]
                    };
                    let _ = inject(release);
                }
                return Err(InputRejected.into());
            }
            return Ok(());
        }
    }
    send_unicode_char(ch, inject)
}

fn unicode_pacing(total_chars: usize) -> Duration {
    if total_chars > 32 {
        Duration::from_millis(2)
    } else {
        Duration::from_millis(20)
    }
}

enum WorkerTaskKind {
    Unicode {
        text: String,
        prefer_scancode: bool,
    },
    Keyboard(key_state::Stroke),
    MouseButton {
        code: u8,
        released: bool,
    },
    MouseEvent {
        event: INPUT,
        per_monitor_dpi: bool,
    },
}

struct WorkerTask {
    kind: WorkerTaskKind,
    prefer_broker: bool,
}

struct UnicodeQueueState {
    queue: VecDeque<WorkerTask>,
    closed: bool,
    cancel_gen: u64,
    in_flight: bool,
}

fn cancel_unicode_queue(
    shared: &std::sync::Arc<(std::sync::Mutex<UnicodeQueueState>, std::sync::Condvar)>,
    pending: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> (Vec<key_state::Stroke>, Vec<u8>) {
    let mut pending_key_ups = Vec::new();
    let mut pending_button_ups = Vec::new();
    let (lock, cvar) = &**shared;
    if let Ok(mut guard) = lock.lock() {
        let dropped = guard.queue.len();
        let mut uninjected_key_downs: Vec<(u8, u8)> = Vec::new();
        let mut uninjected_button_downs: Vec<u8> = Vec::new();
        for task in guard.queue.drain(..) {
            match task.kind {
                WorkerTaskKind::Keyboard(stroke) => {
                    let key_id = (stroke.code, stroke.packet_flags);
                    if !stroke.release {
                        uninjected_key_downs.push(key_id);
                    } else if let Some(pos) = uninjected_key_downs.iter().position(|&k| k == key_id)
                    {
                        // Both down and up were still queued and never reached SendInput.
                        uninjected_key_downs.swap_remove(pos);
                    } else {
                        pending_key_ups.push(stroke);
                    }
                }
                WorkerTaskKind::MouseButton { code, released } => {
                    if !released {
                        uninjected_button_downs.push(code);
                    } else if let Some(pos) =
                        uninjected_button_downs.iter().position(|&b| b == code)
                    {
                        uninjected_button_downs.swap_remove(pos);
                    } else {
                        pending_button_ups.push(code);
                    }
                }
                _ => {}
            }
        }
        guard.cancel_gen = guard.cancel_gen.wrapping_add(1);
        if dropped > 0 {
            pending.fetch_sub(dropped, std::sync::atomic::Ordering::AcqRel);
        }
        cvar.notify_all();
        // Wait briefly for any currently executing worker step to complete so an in-flight
        // press never lands in SendInput after the caller flushes release strokes.
        let wait_deadline = Instant::now() + Duration::from_millis(50);
        while guard.in_flight {
            let now = Instant::now();
            if now >= wait_deadline {
                break;
            }
            match cvar.wait_timeout(guard, wait_deadline - now) {
                Ok((g, _)) => guard = g,
                Err(_) => break,
            }
        }
    }
    (pending_key_ups, pending_button_ups)
}

/// Ordered, cancellable per-session worker for paced multi-character Unicode
/// injection so per-character delays never block the control/video send loop.
#[derive(Default)]
struct UnicodePacer {
    worker: Option<UnicodeWorker>,
}

struct UnicodeWorker {
    shared: std::sync::Arc<(std::sync::Mutex<UnicodeQueueState>, std::sync::Condvar)>,
    pending: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    injection_failed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl UnicodeWorker {
    fn spawn(inject: fn(&[INPUT]) -> Result<usize>) -> Option<Self> {
        let shared = std::sync::Arc::new((
            std::sync::Mutex::new(UnicodeQueueState {
                queue: VecDeque::new(),
                closed: false,
                cancel_gen: 0,
                in_flight: false,
            }),
            std::sync::Condvar::new(),
        ));
        let pending = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let injection_failed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_shared = std::sync::Arc::clone(&shared);
        let worker_pending = std::sync::Arc::clone(&pending);
        let worker_failed = std::sync::Arc::clone(&injection_failed);
        let handle = std::thread::Builder::new()
            .name("unicode-input".into())
            .spawn(move || {
                let mut desktop_binding = thread_desktop::Binding::new();
                loop {
                    let (task, task_gen) = {
                        let (lock, cvar) = &*worker_shared;
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(_) => return,
                        };
                        while guard.queue.is_empty() && !guard.closed {
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if guard.closed {
                            return;
                        }
                        let Some(task) = guard.queue.pop_front() else {
                            continue;
                        };
                        guard.in_flight = matches!(
                            task.kind,
                            WorkerTaskKind::Keyboard(_) | WorkerTaskKind::MouseButton { .. }
                        );
                        (task, guard.cancel_gen)
                    };

                    if !task.prefer_broker {
                        let _ = desktop_binding
                            .sync_input_with_access(thread_desktop::INPUT_DESKTOP_ACCESS);
                    }
                    match task.kind {
                        WorkerTaskKind::Unicode {
                            text,
                            prefer_scancode,
                        } => {
                            let total_chars = text.chars().count();
                            let pacing = unicode_pacing(total_chars);
                            let mut chars = text.chars().peekable();
                            while let Some(ch) = chars.next() {
                                let res = with_broker_preference(task.prefer_broker, || {
                                    send_unicode_single(ch, prefer_scancode, inject)
                                });
                                if res.is_err() {
                                    worker_failed.store(true, std::sync::atomic::Ordering::Release);
                                    break;
                                }
                                if chars.peek().is_some() {
                                    let deadline = Instant::now() + pacing;
                                    let (lock, cvar) = &*worker_shared;
                                    let mut guard = match lock.lock() {
                                        Ok(g) => g,
                                        Err(_) => return,
                                    };
                                    while !guard.closed && guard.cancel_gen == task_gen {
                                        let now = Instant::now();
                                        if now >= deadline {
                                            break;
                                        }
                                        let (next_guard, timeout) =
                                            match cvar.wait_timeout(guard, deadline - now) {
                                                Ok(pair) => pair,
                                                Err(_) => return,
                                            };
                                        guard = next_guard;
                                        if timeout.timed_out() {
                                            break;
                                        }
                                    }
                                    if guard.closed || guard.cancel_gen != task_gen {
                                        break;
                                    }
                                }
                            }
                        }
                        WorkerTaskKind::Keyboard(stroke) => {
                            if with_broker_preference(task.prefer_broker, || {
                                send_keyboard_with(stroke, inject)
                            })
                            .is_err()
                            {
                                worker_failed.store(true, std::sync::atomic::Ordering::Release);
                            }
                        }
                        WorkerTaskKind::MouseButton { code, released } => {
                            if with_broker_preference(task.prefer_broker, || {
                                send_button_with(code, released, inject)
                            })
                            .is_err()
                            {
                                worker_failed.store(true, std::sync::atomic::Ordering::Release);
                            }
                        }
                        WorkerTaskKind::MouseEvent {
                            event,
                            per_monitor_dpi,
                        } => {
                            if with_broker_preference(task.prefer_broker, || {
                                if per_monitor_dpi {
                                    with_per_monitor_dpi(|| send_with(event, inject))
                                } else {
                                    send_with(event, inject)
                                }
                            })
                            .is_err()
                            {
                                worker_failed.store(true, std::sync::atomic::Ordering::Release);
                            }
                        }
                    }
                    worker_pending.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
                    let (lock, cvar) = &*worker_shared;
                    if let Ok(mut guard) = lock.lock() {
                        guard.in_flight = false;
                        cvar.notify_all();
                    }
                }
            })
            .ok()?;
        Some(Self {
            shared,
            pending,
            injection_failed,
            handle: Some(handle),
        })
    }

    fn cancel_handle(&self) -> UnicodeCancelHandle {
        UnicodeCancelHandle {
            shared: std::sync::Arc::clone(&self.shared),
            pending: std::sync::Arc::clone(&self.pending),
        }
    }

    fn cancel_pending(&self) -> (Vec<key_state::Stroke>, Vec<u8>) {
        cancel_unicode_queue(&self.shared, &self.pending)
    }
}

impl Drop for UnicodeWorker {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            guard.closed = true;
            let dropped = guard.queue.len();
            guard.queue.clear();
            guard.cancel_gen = guard.cancel_gen.wrapping_add(1);
            if dropped > 0 {
                self.pending
                    .fetch_sub(dropped, std::sync::atomic::Ordering::AcqRel);
            }
            cvar.notify_all();
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl UnicodePacer {
    const MAX_QUEUED_CHUNKS: usize = 256;
    const MAX_QUEUED_FOLLOWUP_EVENTS: usize = Self::MAX_QUEUED_CHUNKS * 2;

    fn has_pending(&self) -> bool {
        self.worker.as_ref().is_some_and(|worker| {
            worker.pending.load(std::sync::atomic::Ordering::Acquire) > 0
        })
    }

    fn cancel_handle(&self) -> Option<UnicodeCancelHandle> {
        self.worker.as_ref().map(UnicodeWorker::cancel_handle)
    }

    fn cancel_pending(&self) -> (Vec<key_state::Stroke>, Vec<u8>) {
        if let Some(worker) = &self.worker {
            worker.cancel_pending()
        } else {
            (Vec::new(), Vec::new())
        }
    }

    fn take_injection_failed(&self) -> bool {
        self.worker.as_ref().is_some_and(|worker| {
            worker
                .injection_failed
                .swap(false, std::sync::atomic::Ordering::AcqRel)
        })
    }

    fn enqueue_task(
        &mut self,
        task: WorkerTask,
        max_queue_len: usize,
        inject: fn(&[INPUT]) -> Result<usize>,
    ) -> bool {
        if self.worker.is_none() {
            self.worker = UnicodeWorker::spawn(inject);
        }
        let Some(worker) = &self.worker else {
            return false;
        };
        let (lock, cvar) = &*worker.shared;
        if let Ok(mut guard) = lock.lock() {
            if !guard.closed && guard.queue.len() < max_queue_len {
                guard.queue.push_back(task);
                worker
                    .pending
                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                cvar.notify_all();
                return true;
            }
        }
        false
    }

    fn enqueue_keyboard(
        &mut self,
        stroke: key_state::Stroke,
        prefer_broker: bool,
        inject: fn(&[INPUT]) -> Result<usize>,
    ) -> Result<()> {
        if self.enqueue_task(
            WorkerTask {
                kind: WorkerTaskKind::Keyboard(stroke),
                prefer_broker,
            },
            Self::MAX_QUEUED_FOLLOWUP_EVENTS,
            inject,
        ) {
            return Ok(());
        }
        if self.worker.is_some() {
            return Err(InputRejected.into());
        }
        send_keyboard_with(stroke, inject)
    }

    fn enqueue_mouse_button(
        &mut self,
        code: u8,
        released: bool,
        prefer_broker: bool,
        inject: fn(&[INPUT]) -> Result<usize>,
    ) -> Result<()> {
        if self.enqueue_task(
            WorkerTask {
                kind: WorkerTaskKind::MouseButton { code, released },
                prefer_broker,
            },
            Self::MAX_QUEUED_FOLLOWUP_EVENTS,
            inject,
        ) {
            return Ok(());
        }
        if self.worker.is_some() {
            return Err(InputRejected.into());
        }
        send_button_with(code, released, inject)
    }

    fn enqueue_mouse_event(
        &mut self,
        event: INPUT,
        per_monitor_dpi: bool,
        prefer_broker: bool,
        inject: fn(&[INPUT]) -> Result<usize>,
    ) -> Result<()> {
        if self.enqueue_task(
            WorkerTask {
                kind: WorkerTaskKind::MouseEvent {
                    event,
                    per_monitor_dpi,
                },
                prefer_broker,
            },
            Self::MAX_QUEUED_FOLLOWUP_EVENTS,
            inject,
        ) {
            return Ok(());
        }
        if self.worker.is_some() {
            return Err(InputRejected.into());
        }
        if per_monitor_dpi {
            with_per_monitor_dpi(|| send_with(event, inject))
        } else {
            send_with(event, inject)
        }
    }

    fn dispatch(
        &mut self,
        bytes: &[u8],
        prefer_scancode: bool,
        prefer_broker: bool,
        inject: fn(&[INPUT]) -> Result<usize>,
    ) -> Result<()> {
        let text = std::str::from_utf8(bytes).unwrap_or_default();
        if text.is_empty() {
            return Ok(());
        }
        // Windows clipboard text uses CRLF. Emit just one Enter per newline.
        let normalized;
        let text = if text.contains("\r\n") {
            normalized = text.replace("\r\n", "\n");
            normalized.as_str()
        } else {
            text
        };
        let mut chars = text.chars();
        let first = chars.next().unwrap();
        // Fast path: single-character commit with no queued work injects
        // immediately without spawning a thread or sleeping.
        if chars.next().is_none() && !self.has_pending() {
            return send_unicode_single(first, prefer_scancode, inject);
        }

        if !self.enqueue_task(
            WorkerTask {
                kind: WorkerTaskKind::Unicode {
                    text: text.to_owned(),
                    prefer_scancode,
                },
                prefer_broker,
            },
            Self::MAX_QUEUED_CHUNKS,
            inject,
        ) && self.worker.is_none()
        {
            // Fallback if OS thread creation fails: inject the first char only
            // rather than stalling the video loop.
            return send_unicode_single(first, prefer_scancode, inject);
        }
        Ok(())
    }
}

pub(crate) fn send_secure_text(text: &str) -> Result<()> {
    // LogonUI (Windows 11 PIN / Password credential provider) drops or misorders
    // simultaneous KEYEVENTF_UNICODE keydowns (especially repeated characters).
    // Deliver each character as an individual [down, up] sequence with brief pacing.
    let mut buf = [0u16; 2];
    for ch in text.chars() {
        let units = ch.encode_utf16(&mut buf);
        let mut events = Vec::with_capacity(units.len() * 2);
        for &unit in units.iter() {
            events.push(keyboard_input(0, unit, KEYEVENTF_UNICODE));
        }
        for &unit in units.iter() {
            events.push(keyboard_input(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
        }
        submit_unicode(&events, crate::secure_input_client::inject_winlogon)?;
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

fn secure_vk_events(vk: u8) -> [INPUT; 2] {
        let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) as u16 };
        let mut flags = KEYBD_EVENT_FLAGS::default();
        if key_scan::extended(vk) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        let down = if scan != 0 {
            keyboard_input(0, scan, flags | KEYEVENTF_SCANCODE)
        } else {
            keyboard_input(u16::from(vk), 0, flags)
        };
        let up = if scan != 0 {
            keyboard_input(0, scan, flags | KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP)
        } else {
            keyboard_input(u16::from(vk), 0, flags | KEYEVENTF_KEYUP)
        };
        [down, up]
}

pub(crate) fn send_secure_vk(vk: u8) -> Result<()> {
        if crate::secure_input_client::inject_winlogon(&secure_vk_events(vk))? == 2 {
            Ok(())
        } else {
            Err(InputRejected.into())
        }
}

pub(crate) fn send_secure_ctrl_a() -> Result<()> {
    let events = [
        keyboard_input(0x11, 0, KEYBD_EVENT_FLAGS::default()),
        keyboard_input(0x41, 0, KEYBD_EVENT_FLAGS::default()),
        keyboard_input(0x41, 0, KEYEVENTF_KEYUP),
        keyboard_input(0x11, 0, KEYEVENTF_KEYUP),
    ];
    if crate::secure_input_client::inject_winlogon(&events)? == events.len() {
        Ok(())
    } else {
        Err(InputRejected.into())
    }
}

/// Press a key on whichever input desktop is currently active (the lock-screen
/// curtain lives on the Default desktop, the credential prompt on Winlogon).
/// Used only for the initial curtain-dismiss key, never for credential input.
pub(crate) fn send_desktop_vk(vk: u8) -> Result<()> {
        match crate::secure_input_client::inject_events(&secure_vk_events(vk))? {
            Some(2) => Ok(()),
            _ => Err(InputRejected.into()),
        }
}

fn submit_unicode(events: &[INPUT], mut submit: impl FnMut(&[INPUT]) -> Result<usize>) -> Result<()> {
    if events.is_empty() {
        return Ok(());
    }
    let delivered = submit(events)?;
    if delivered == events.len() {
        return Ok(());
    }

    let units = events.len() / 2;
    let first_pending_release = units.max(delivered);
    let last_pressed_release = units + units.min(delivered);
    if first_pending_release < last_pressed_release {
        let _ = submit(&events[first_pending_release..last_pressed_release]);
    }
    Err(InputRejected.into())
}

fn next_input(queue: &mut VecDeque<PendingInput>) -> Option<PendingInput> {
    let mut first = queue.pop_front()?;
    let mut index = 0;
    while let Some(next) = queue.get(index) {
        match input_batch::batch(first.as_mut_slice(), next.as_slice()) {
            input_batch::Batch::Merged => {
                queue.remove(index);
            }
            input_batch::Batch::Skip => index += 1,
            input_batch::Batch::Stop => break,
        }
    }
    Some(first)
}

impl SessionInput {
    pub fn take_display_shortcut(&mut self) -> Option<usize> {
        self.display_shortcut.take()
    }

    pub fn take_cursor_toggle(&mut self) -> bool {
        std::mem::take(&mut self.cursor_toggled)
    }

    fn probe_uipi_on_non_secure(&mut self, now: Instant) -> bool {
        if self.desktop.is_secure() {
            return false;
        }
        let broker_configured = crate::secure_input_client::configured();
        if let Some(block) = self.uipi_probe.check_cursor_point() {
            if let Some(message) =
                self.uipi_diagnostics
                    .record_blocked_with_broker(now, block, broker_configured)
            {
                eprintln!("{message}");
            }
            true
        } else {
            self.uipi_diagnostics.record_allowed();
            false
        }
    }

    fn prefer_broker_for_uipi(
        secure_desktop: bool,
        broker_configured: bool,
        uipi_blocked: bool,
    ) -> bool {
        secure_desktop || (broker_configured && uipi_blocked)
    }

    fn should_prefer_broker(&mut self, now: Instant) -> bool {
        if self.desktop.is_secure() {
            return true;
        }
        if !crate::secure_input_client::configured() {
            return false;
        }
        let uipi_blocked = self.probe_uipi_on_non_secure(now);
        Self::prefer_broker_for_uipi(false, true, uipi_blocked)
    }

    pub fn new(settings: Settings) -> Self {
        let mut input = Self::default();
        #[cfg(test)]
        {
            input.test_arbiter = None;
        }
        input.is_primary = settings.is_primary;
        input.policy = policy::Policy::new(settings.controls);
        input.keys = key_state::Keyboard::new(settings.keyboard);
        input.gamepads = crate::gamepad::Gamepads::new(settings.gamepads);
        input.pointers = settings.native_pointer.then(native_pointer::Pointers::default);
        input.desktop.follow_input();
        input
    }

    #[allow(dead_code)]
    pub fn session_id(&self) -> u64 {
        self.session_id
    }

    #[allow(dead_code)]
    pub fn set_primary(&mut self, is_primary: bool) {
        self.is_primary = is_primary;
    }

    #[allow(dead_code)]
    pub fn set_kbm_allowed(&mut self, allowed: bool) {
        self.kbm_allowed = allowed;
    }

    fn check_kbm_arbiter(&self, now: Instant) -> LeaseDecision {
        #[cfg(test)]
        if let Some(arbiter) = &self.test_arbiter {
            let mut guard = arbiter.lock().unwrap_or_else(|e| e.into_inner());
            return guard.check_kbm(self.session_id, self.is_primary, self.kbm_allowed, now);
        }
        let mut guard = input_arbiter::global_input_arbiter()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.check_kbm(self.session_id, self.is_primary, self.kbm_allowed, now)
    }

    fn release_arbiter_session(&self) -> bool {
        #[cfg(test)]
        if let Some(arbiter) = &self.test_arbiter {
            let mut guard = arbiter.lock().unwrap_or_else(|e| e.into_inner());
            return guard.release_session(self.session_id);
        }
        let mut guard = input_arbiter::global_input_arbiter()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.release_session(self.session_id)
    }

    const CONTROL_SILENCE_STOP_REPEAT: Duration = Duration::from_millis(450);
    const CONTROL_SILENCE_RELEASE_HELD: Duration = Duration::from_millis(1500);

    fn sync_held_snapshot(&self) {
        let mut snap = self.held_snapshot.lock().unwrap_or_else(|e| e.into_inner());
        snap.keys.clear();
        snap.keys.extend(self.keys.releases());
        snap.buttons.clear();
        snap.buttons.extend(self.buttons.held());
        snap.secure_touch = self.secure_touch_id.is_some();
        snap.pacer_cancel = self.unicode_pacer.cancel_handle();
        snap.revoked = false;
    }

    fn enforce_control_liveness(&mut self, now: Instant) {
        let Some(last_pkt) = self.last_control_packet_at else {
            return;
        };
        let silence = now.saturating_duration_since(last_pkt);
        if silence >= Self::CONTROL_SILENCE_STOP_REPEAT {
            self.keys.cancel_repeat();
        }
        if silence >= Self::CONTROL_SILENCE_RELEASE_HELD {
            let has_held = self.keys.releases().next().is_some()
                || self.buttons.held().next().is_some()
                || self.secure_touch_id.is_some()
                || self.unicode_pacer.has_pending();
            if has_held {
                let prefer_broker = self.should_prefer_broker(now);
                let _ = with_broker_preference(prefer_broker, || self.release_held_input());
            }
            self.release_arbiter_session();
        }
    }

    fn clear_if_revoked(&mut self) -> bool {
        let was_revoked = {
            let mut snap = self.held_snapshot.lock().unwrap_or_else(|e| e.into_inner());
            if snap.revoked {
                snap.revoked = false;
                snap.keys.clear();
                snap.buttons.clear();
                snap.secure_touch = false;
                snap.pacer_cancel = None;
                true
            } else {
                false
            }
        };
        if was_revoked {
            let (key_ups, button_ups) = self.unicode_pacer.cancel_pending();
            if !key_ups.is_empty() || !button_ups.is_empty() {
                let prefer_broker = Self::prefer_broker_for_uipi(
                    self.desktop.is_secure(),
                    crate::secure_input_client::configured(),
                    self.uipi_diagnostics.is_blocked(),
                );
                let inject_fn = self.injector();
                with_broker_preference(prefer_broker, || {
                    Self::flush_cancelled_releases(inject_fn, key_ups, button_ups);
                });
            }
            self.keys.clear_held();
            let _ = self.buttons.release_all(|_, _| Ok::<_, ()>(()));
            self.locked_abs_anchor = None;
            self.secure_touch_id = None;
            if let Some(pointers) = &mut self.pointers {
                pointers.cancel();
            }
        }
        was_revoked
    }

    fn release_previous_session_held(
        previous_session: u64,
        inject_fn: fn(&[INPUT]) -> Result<usize>,
    ) {
        let target = {
            let reg = session_held_registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            reg.get(&previous_session).cloned()
        };
        let Some(target) = target else {
            return;
        };
        let (keys, buttons, secure_touch, pacer_cancel) = {
            let mut snap = target.lock().unwrap_or_else(|e| e.into_inner());
            snap.revoked = true;
            (
                std::mem::take(&mut snap.keys),
                std::mem::take(&mut snap.buttons),
                std::mem::take(&mut snap.secure_touch),
                snap.pacer_cancel.take(),
            )
        };
        if let Some(cancel) = pacer_cancel {
            let (pacer_key_ups, pacer_button_ups) = cancel.cancel_pending();
            Self::flush_cancelled_releases(inject_fn, pacer_key_ups, pacer_button_ups);
        }
        if secure_touch {
            let _ = send_button_with(1, true, inject_fn);
        }
        for stroke in keys {
            let _ = send_keyboard_with(stroke, inject_fn);
        }
        for code in buttons {
            let _ = send_button_with(code, true, inject_fn);
        }
    }
    fn injector(&self) -> fn(&[INPUT]) -> Result<usize> {
        #[cfg(test)]
        if let Some(f) = self.test_inject {
            return f;
        }
        inject
    }

    pub fn poll_pointers(&mut self) {
        if let Some(pointers) = &mut self.pointers {
            pointers.poll(|| self.target.as_ref().is_some_and(|target| {
                target.with_viewport(|viewport| viewport.is_some())
            }));
        }
    }
    pub fn poll_keyboard(&mut self) -> Result<()> {
        let now = Instant::now();
        self.clear_if_revoked();
        self.enforce_control_liveness(now);
        self.sync_worker_failures();
        let prefer_broker = self.should_prefer_broker(now);
        let inject_fn = self.injector();
        let result = with_broker_preference(prefer_broker, || {
            if self.unicode_pacer.has_pending() {
                self.keys.poll(now, |stroke| {
                    self.unicode_pacer
                        .enqueue_keyboard(stroke, prefer_broker, inject_fn)
                })
            } else {
                self.keys
                    .poll(now, |stroke| send_keyboard_with(stroke, inject_fn))
            }
        });
        self.input_result(result).map(|_| ())
    }
    pub fn poll_mouse(&mut self) -> Result<bool> {
        let now = Instant::now();
        self.clear_if_revoked();
        self.enforce_control_liveness(now);
        self.sync_worker_failures();
        let prefer_broker = self.should_prefer_broker(now);
        let inject_fn = self.injector();
        let result = with_broker_preference(prefer_broker, || {
            if self.unicode_pacer.has_pending() {
                self.buttons.poll(now, |code, released| {
                    self.unicode_pacer
                        .enqueue_mouse_button(code, released, prefer_broker, inject_fn)
                })
            } else {
                self.buttons.poll(now, |code, released| {
                    send_button_with(code, released, inject_fn)
                })
            }
        });
        self.input_result(result)
    }
    pub fn select_target(&mut self, target: PointerTarget) -> Result<()> {
        let prev_monitor = self.target.as_ref().map(|t| t.monitor);
        if self.target.as_ref() != Some(&target) {
            self.locked_abs_anchor = None;
            if let Some(pointers) = &mut self.pointers {
                pointers.cancel();
            }
        }
        // Some receivers suppress repeated absolute coordinates. Preserve the
        // remote pointer location on a new output even when the next event is only a click.
        let mut warped_by_absolute = false;
        if let Some((point, extent)) = self.absolute {
            self.absolute_position_pending = true;
            if self.input_result(target.send_absolute(point, extent))? {
                self.absolute_position_pending = false;
                warped_by_absolute = true;
            }
        }
        // When switching to a different monitor (e.g. extending to a virtual display)
        // or starting on a secondary display while using relative/trackpad input,
        // ensure the OS cursor is not left stranded on another monitor.
        if !warped_by_absolute && prev_monitor != Some(target.monitor) {
            target.warp_cursor_into_monitor_if_outside(prev_monitor.is_some());
        }
        self.target = Some(target);
        Ok(())
    }
    pub fn receive(
        &mut self,
        key_bytes: &[u8; 16],
        wire: &[u8],
    ) -> Result<Option<crate::video_control::VideoRequest>> {
        if !(28..=65539).contains(&wire.len()) {
            return Ok(None);
        }
        if wire.len() <= 128 {
            let mut stack = [0u8; 128];
            stack[..wire.len()].copy_from_slice(wire);
            self.receive_in_place(key_bytes, &mut stack[..wire.len()])
        } else {
            let mut record = wire.to_vec();
            self.receive_in_place(key_bytes, &mut record)
        }
    }

    pub fn receive_in_place(
        &mut self,
        key_bytes: &[u8; 16],
        record: &mut [u8],
    ) -> Result<Option<crate::video_control::VideoRequest>> {
        if !(28..=65539).contains(&record.len()) {
            return Ok(None);
        }
        if !media_crypto::control(key_bytes, false, false, 0, record) {
            return Ok(None);
        }
        let seq = u32::from_le_bytes(record[4..8].try_into()?);
        if !self.replay.accept(seq) {
            return Ok(None);
        }
        self.last_control_packet_at = Some(Instant::now());
        let kind = u16::from_le_bytes(record[24..26].try_into()?);
        let body = &record[28..];
        if kind != 0x0206 {
            let request = crate::video_control::VideoRequest::decode(kind, body);
            if request.is_some() {
                self.flush_input()?;
            }
            return Ok(request);
        }
        if !unsafe { input_batch::pl_valid_input(body.as_ptr(), body.len()) } {
            return Ok(None);
        }
        // Larger input messages are text and cannot be batched. Bound queued
        // work even if ENet keeps returning records without yielding.
        if body.len() > 36 {
            self.flush_input()?;
            self.deliver_input(body)?;
        } else {
            self.pending.push_back(PendingInput::from_slice(body));
            if self.pending.len() == 32 {
                self.flush_input()?;
            }
        }
        Ok(None)
    }

    pub fn flush_input(&mut self) -> Result<()> {
        while let Some(packet) = next_input(&mut self.pending) {
            if !self.deliver_input(packet.as_slice())? {
                // For example, a rejected pointer move and the clicks that
                // follow it cannot safely be delivered at the old position.
                self.pending.clear();
                break;
            }
        }
        Ok(())
    }

    fn deliver_input(&mut self, body: &[u8]) -> Result<bool> {
        self.desktop.probe_if_due();
        self.sync_worker_failures();
        if self.needs_recovery {
            self.desktop.follow_input();
            let prefer_broker = self.should_prefer_broker(Instant::now());
            let releases = with_broker_preference(prefer_broker, || self.release_held_input());
            if !self.input_result(releases)? {
                return Ok(false);
            }
            self.needs_recovery = false;
        }
        if !self.poll_mouse()? {
            return Ok(false);
        }
        let prefer_broker = self.should_prefer_broker(Instant::now());
        let mut result = with_broker_preference(prefer_broker, || self.input(body));
        if matches!(&result, Err(error) if error.is::<InputRejected>()) {
            let status = self.desktop.sync_now();
            if matches!(
                status,
                thread_desktop::SyncStatus::Switched | thread_desktop::SyncStatus::AccessDenied
            ) {
                let retry_broker = self.should_prefer_broker(Instant::now());
                result = with_broker_preference(retry_broker, || self.input(body));
            }
        }
        if result.is_ok() && !crate::secure_input_client::configured() {
            let _ = self.probe_uipi_on_non_secure(Instant::now());
        }
        self.input_result(result)
    }

    fn flush_cancelled_releases(
        inject_fn: fn(&[INPUT]) -> Result<usize>,
        key_ups: Vec<key_state::Stroke>,
        button_ups: Vec<u8>,
    ) {
        for stroke in key_ups {
            let _ = send_keyboard_with(stroke, inject_fn);
        }
        for code in button_ups {
            let _ = send_button_with(code, true, inject_fn);
        }
    }

    fn enter_recovery(&mut self) {
        if !self.needs_recovery {
            let (key_ups, button_ups) = self.unicode_pacer.cancel_pending();
            let inject_fn = self.injector();
            Self::flush_cancelled_releases(inject_fn, key_ups, button_ups);
            self.keys.cancel_repeat();
            self.buttons.cancel_pending();
            if !self.absolute_position_pending {
                self.absolute = None;
            }
            self.locked_abs_anchor = None;
            self.policy.clear_wheel_remainders();
            if let Some(pointers) = &mut self.pointers {
                pointers.cancel();
            }
            self.needs_recovery = true;
        }
    }

    fn sync_worker_failures(&mut self) {
        if self.unicode_pacer.take_injection_failed() {
            self.enter_recovery();
        }
    }

    fn release_held_input(&mut self) -> Result<()> {
        let (key_ups, button_ups) = self.unicode_pacer.cancel_pending();
        let _ = self.unicode_pacer.take_injection_failed();
        let mut first_err: Option<anyhow::Error> = None;
        if let Err(err) = self.release_secure_touch() {
            first_err.get_or_insert(err);
        }
        let inject_fn = self.injector();
        Self::flush_cancelled_releases(inject_fn, key_ups, button_ups);
        if let Err(err) = self
            .keys
            .release_held(|stroke| send_keyboard_with(stroke, inject_fn))
        {
            first_err.get_or_insert(err);
        }
        if let Err(err) = self
            .buttons
            .release_all(|code, released| send_button_with(code, released, inject_fn))
        {
            first_err.get_or_insert(err);
        }
        self.locked_abs_anchor = None;
        self.sync_held_snapshot();
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    fn input_result(&mut self, result: Result<()>) -> Result<bool> {
        match result {
            Ok(()) => Ok(true),
            Err(error) if error.is::<InputRejected>() => {
                self.enter_recovery();
                let now = Instant::now();
                let uipi_blocked = self.probe_uipi_on_non_secure(now);
                if !uipi_blocked
                    && self
                        .last_rejection
                        .is_none_or(|previous| now - previous >= Duration::from_secs(5))
                {
                    eprintln!("Input: {error}; releases will be retried on the next input");
                    self.last_rejection = Some(now);
                }
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    fn input(&mut self, body: &[u8]) -> Result<()> {
        if !unsafe { input_batch::pl_valid_input(body.as_ptr(), body.len()) } {
            return Ok(());
        }
        let magic = u32::from_le_bytes(body[4..8].try_into()?);
        if !self.policy.allows(magic) {
            return Ok(());
        }
        let short = |i| i32::from(i16::from_be_bytes([body[i], body[i + 1]]));
        let prefer_broker = PREFER_SECURE_BROKER.get();
        let inject_fn = self.injector();
        let is_kbm = matches!(
            magic,
            3 | 4
                | 5
                | 7
                | 8
                | 9
                | VERTICAL_WHEEL
                | HORIZONTAL_WHEEL
                | 0x17
                | pointer_packet::TOUCH
                | pointer_packet::PEN
        );
        if is_kbm {
            self.clear_if_revoked();
            match self.check_kbm_arbiter(Instant::now()) {
                LeaseDecision::Allow => {}
                LeaseDecision::Deny => return Ok(()),
                LeaseDecision::SwitchFrom { previous_session } => {
                    if previous_session == self.session_id {
                        let _ = self.release_held_input();
                        self.locked_abs_anchor = None;
                        if !self.kbm_allowed {
                            return Ok(());
                        }
                    } else {
                        Self::release_previous_session_held(previous_session, inject_fn);
                        self.locked_abs_anchor = None;
                    }
                }
            }
        }
        match magic {
            3 | 4 => {
                let mut k = keyboard::Key {
                    code: 0,
                    flags: 0,
                    modifiers: 0,
                    release: false,
                };
                if !keyboard::pl_read_key(body.try_into()?, &mut k) {
                    return Ok(());
                }
                if !k.release
                    && k.code == 0x2E
                    && ((k.modifiers | self.keys.held_modifiers()) & 0b110) == 0b110
                    && crate::secure_input_client::configured()
                {
                    let _ = crate::secure_input_client::send_sas();
                }
                #[cfg(windows)]
                if !k.release
                    && k.code == 0x4C
                    && ((k.modifiers & 0x08) != 0 || self.keys.is_meta_held())
                    && ((k.modifiers | self.keys.held_modifiers()) & 0b111) == 0
                {
                    // Windows SendInput ignores synthetic Win+L for security; invoke
                    // LockWorkStation directly (releasing held keys first so Win doesn't stick).
                    let releases: Vec<_> = self.keys.releases().collect();
                    for stroke in releases {
                        let _ = send_keyboard_with(stroke, inject_fn);
                    }
                    self.keys.clear_held();
                    {
                        #[link(name = "user32")]
                        extern "system" {
                            fn LockWorkStation() -> i32;
                        }
                        let ok = unsafe { LockWorkStation() };
                        if ok == 0 {
                            eprintln!(
                                "[piulink-host] LockWorkStation returned 0 (likely running in non-interactive Session 0)"
                            );
                        }
                    }
                    return Ok(());
                }
                let shortcut = if self.unicode_pacer.has_pending() {
                    self.keys.update(k, Instant::now(), |stroke| {
                        self.unicode_pacer
                            .enqueue_keyboard(stroke, prefer_broker, inject_fn)
                    })?
                } else {
                    self.keys
                        .update(k, Instant::now(), |stroke| send_keyboard_with(stroke, inject_fn))?
                };
                match shortcut {
                    Some(key_state::Shortcut::Display(index)) => self.display_shortcut = Some(index),
                    Some(key_state::Shortcut::ToggleCursor) => self.cursor_toggled = !self.cursor_toggled,
                    None => {}
                }
                self.sync_held_snapshot();
            }
            7 => {
                let dx = short(8);
                let dy = short(10);
                let event = mouse(MOUSEEVENTF_MOVE, dx, dy, 0);
                if self.unicode_pacer.has_pending() {
                    self.unicode_pacer.enqueue_mouse_event(
                        event,
                        false,
                        prefer_broker,
                        inject_fn,
                    )?;
                } else {
                    send_with(event, inject_fn)?;
                }
                if (dx != 0 || dy != 0)
                    && !self.desktop.is_secure()
                    && crate::media::is_cursor_hidden_for_game()
                {
                    crate::media::note_hidden_cursor_motion();
                }
                self.locked_abs_anchor = None;
                self.absolute = None;
                self.absolute_position_pending = false;
                self.relative_pointer = true;
                self.buttons.relative_motion();
            }
            5 => {
                let point = [short(8), short(10)];
                let extent = [short(14), short(16)];
                let locked_host_pixel = if !self.desktop.is_secure()
                    && self.target.is_some()
                    && crate::media::is_cursor_hidden_for_game()
                {
                    self.target
                        .as_ref()
                        .and_then(|target| target.host_pixel(point, extent))
                } else {
                    None
                };
                if let Some(px) = locked_host_pixel {
                    if let Some([dx, dy]) =
                        convert_locked_absolute_pixel(&mut self.locked_abs_anchor, px, extent)
                    {
                        let event = mouse(MOUSEEVENTF_MOVE, dx, dy, 0);
                        if self.unicode_pacer.has_pending() {
                            self.unicode_pacer.enqueue_mouse_event(
                                event,
                                false,
                                prefer_broker,
                                inject_fn,
                            )?;
                        } else {
                            send_with(event, inject_fn)?;
                        }
                        crate::media::note_hidden_cursor_motion();
                    }
                    self.absolute = None;
                    self.absolute_position_pending = false;
                    self.relative_pointer = true;
                    self.buttons.relative_motion();
                } else {
                    self.locked_abs_anchor = None;
                    self.absolute = Some((point, extent));
                    self.relative_pointer = false;
                    self.absolute_position_pending = true;
                    if let Some(target) = &self.target {
                        if self.unicode_pacer.has_pending() {
                            let event = target.absolute_event(point, extent)?;
                            self.unicode_pacer.enqueue_mouse_event(
                                event,
                                true,
                                prefer_broker,
                                inject_fn,
                            )?;
                        } else {
                            target.send_absolute_with(point, extent, inject_fn)?;
                        }
                        self.absolute_position_pending = false;
                    }
                }
            }
            8 | 9 => {
                let code = body[8];
                if magic == 8 && (self.absolute_position_pending || self.absolute.is_some_and(|(point, extent)| {
                    !self.target.as_ref().is_some_and(|target| target.with_viewport(|view| {
                        view.and_then(|viewport| viewport.absolute(point, extent)).is_some()
                    }))
                })) {
                    return Ok(());
                }
                if (1..=5).contains(&code) {
                    if self.unicode_pacer.has_pending() {
                        self.buttons.update(
                            code,
                            magic == 9,
                            !self.relative_pointer,
                            Instant::now(),
                            |c, released| {
                                self.unicode_pacer.enqueue_mouse_button(
                                    c,
                                    released,
                                    prefer_broker,
                                    inject_fn,
                                )
                            },
                        )?;
                    } else {
                        self.buttons.update(
                            code,
                            magic == 9,
                            !self.relative_pointer,
                            Instant::now(),
                            |c, released| send_button_with(c, released, inject_fn),
                        )?;
                    }
                    self.sync_held_snapshot();
                }
            }
            VERTICAL_WHEEL | HORIZONTAL_WHEEL => {
                let horizontal = magic == HORIZONTAL_WHEEL;
                let delta = i16::from_be_bytes([body[8], body[9]]);
                if let Some(delta) = self.policy.wheel_distance(horizontal, delta) {
                    let flags = if horizontal { MOUSEEVENTF_HWHEEL } else { MOUSEEVENTF_WHEEL };
                    let event = mouse(flags, 0, 0, delta as u32);
                    if self.unicode_pacer.has_pending() {
                        self.unicode_pacer.enqueue_mouse_event(
                            event,
                            false,
                            prefer_broker,
                            inject_fn,
                        )?;
                    } else {
                        send_with(event, inject_fn)?;
                    }
                }
            }
            0x17 => {
                let prefer_scancode = self.desktop.is_secure() || is_password_focus();
                self.unicode_pacer
                    .dispatch(&body[8..], prefer_scancode, prefer_broker, inject_fn)?;
                self.sync_held_snapshot();
            }
            pointer_packet::TOUCH | pointer_packet::PEN => {
                if let Some(packet) = pointer_packet::Packet::decode(body) {
                    if self.desktop.is_secure() {
                        if let Some(pointers) = &mut self.pointers {
                            pointers.cancel();
                        }
                        self.send_secure_touch(packet)?;
                    } else {
                        self.release_secure_touch()?;
                        if let (Some(pointers), Some(target)) = (&mut self.pointers, &self.target) {
                            target.with_screen_viewport(|viewport| pointers.update_screen(packet, viewport));
                        }
                    }
                    self.sync_held_snapshot();
                }
            }
            _ => {
                if let Some((index, event)) = crate::gamepad_report::Event::decode(magic, body) {
                    self.gamepads.dispatch(index, event);
                }
            }
        }
        Ok(())
    }

    fn release_secure_touch(&mut self) -> Result<()> {
        if self.secure_touch_id.is_some() {
            send_button(1, true)?;
            self.secure_touch_id = None;
        }
        Ok(())
    }

    fn send_secure_touch(&mut self, packet: pointer_packet::Packet) -> Result<()> {
        const EXTENT: [i32; 2] = [10_000, 10_000];
        let id = match packet.tool {
            pointer_packet::Tool::Touch { id, .. } => id,
            pointer_packet::Tool::Pen { .. } => u32::MAX,
        };
        let point = [
            (packet.point[0] * EXTENT[0] as f32).round() as i32,
            (packet.point[1] * EXTENT[1] as f32).round() as i32,
        ];
        match packet.event {
            pointer_packet::Event::Down if self.secure_touch_id.is_none() => {
                let Some(target) = &self.target else { return Ok(()) };
                target.send_absolute(point, EXTENT)?;
                send_button(1, false)?;
                self.secure_touch_id = Some(id);
            }
            pointer_packet::Event::Hover if self.secure_touch_id.is_none() => {
                if let Some(target) = &self.target {
                    target.send_absolute(point, EXTENT)?;
                }
            }
            pointer_packet::Event::Move if self.secure_touch_id == Some(id) => {
                if let Some(target) = &self.target {
                    target.send_absolute(point, EXTENT)?;
                }
            }
            pointer_packet::Event::Up | pointer_packet::Event::Cancel | pointer_packet::Event::Leave
                if self.secure_touch_id == Some(id) =>
            {
                self.release_secure_touch()?;
            }
            pointer_packet::Event::CancelAll => self.release_secure_touch()?,
            _ => {}
        }
        Ok(())
    }
}
impl Drop for SessionInput {
    fn drop(&mut self) {
        self.desktop.follow_input();
        let already_revoked = self.clear_if_revoked();
        if let Ok(mut reg) = session_held_registry().lock() {
            reg.remove(&self.session_id);
        }
        self.release_arbiter_session();
        input_arbiter::global_gamepad_pool().release_session(self.session_id);
        let (pacer_key_ups, pacer_button_ups) = self.unicode_pacer.cancel_pending();
        self.unicode_pacer.worker.take();
        let prefer_broker = Self::prefer_broker_for_uipi(
            self.desktop.is_secure(),
            crate::secure_input_client::configured(),
            self.uipi_diagnostics.is_blocked(),
        );
        let inject_fn = self.injector();
        with_broker_preference(prefer_broker, || {
            Self::flush_cancelled_releases(inject_fn, pacer_key_ups, pacer_button_ups);
            if already_revoked {
                return;
            }
            if self.secure_touch_id.take().is_some() {
                let _ = send_button_with(1, true, inject_fn);
            }
            for stroke in self.keys.releases() {
                let _ = send_keyboard_with(stroke, inject_fn);
            }
            for b in self.buttons.held() {
                let _ = send_button_with(b, true, inject_fn);
            }
        });
    }
}
#[cfg(test)]
#[path = "tests/pen_touch_desktop.rs"]
mod pointer_desktop;

#[cfg(test)]
#[path = "tests/input_policy_desktop.rs"]
mod policy_desktop;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_absolute_pixels_suppress_initial_teleport_and_emit_relative_deltas() {
        let mut anchor = None;
        // First packet at upper-left (300, 120) must anchor without emitting a sky-slam jump.
        assert_eq!(
            convert_locked_absolute_pixel(&mut anchor, [300, 120], [1920, 1080]),
            None
        );
        // Subsequent packets emit pure relative host-pixel deltas.
        assert_eq!(
            convert_locked_absolute_pixel(&mut anchor, [314, 115], [1920, 1080]),
            Some([14, -5])
        );
        assert_eq!(
            convert_locked_absolute_pixel(&mut anchor, [314, 115], [1920, 1080]),
            None
        );
        // Viewport extent change re-anchors cleanly without jumping.
        assert_eq!(
            convert_locked_absolute_pixel(&mut anchor, [600, 400], [2560, 1440]),
            None
        );
        assert_eq!(
            convert_locked_absolute_pixel(&mut anchor, [590, 412], [2560, 1440]),
            Some([-10, 12])
        );
    }

    #[test]
    fn absolute_press_waits_for_a_resolved_capture_target() {
        REJECT_INPUT.set(true);
        let mut input = SessionInput::default();
        let mut position = [0u8; 18];
        position[..4].copy_from_slice(&14u32.to_be_bytes());
        position[4..8].copy_from_slice(&5u32.to_le_bytes());
        position[14..16].copy_from_slice(&1000i16.to_be_bytes());
        position[16..18].copy_from_slice(&1000i16.to_be_bytes());
        let press = [0, 0, 0, 5, 8, 0, 0, 0, 1];
        input.input(&position).unwrap();
        assert!(input.absolute_position_pending);
        assert!(input.input(&press).is_ok());
        let missing = PointerTarget { monitor: 0, video: [1280, 720] };
        assert!(missing.send_absolute([0, 0], [1000, 1000]).is_err());
        input.select_target(missing).unwrap();
        assert!(input.absolute_position_pending);
        assert!(input.input(&press).is_ok());
        assert!(input.buttons.held().next().is_none());
        REJECT_INPUT.set(false);
    }

    #[test]
    fn secure_contact_keeps_its_release_after_windows_rejects_input() {
        REJECT_INPUT.set(true);
        let mut input = SessionInput::default();
        input.secure_touch_id = Some(17);
        let rejected = input.release_secure_touch();
        assert!(!input.input_result(rejected).unwrap());
        assert_eq!(input.secure_touch_id, Some(17));
        assert!(input.release_held_input().is_err());
        assert_eq!(input.secure_touch_id, Some(17));
        drop(input);
        REJECT_INPUT.set(false);
    }

    #[test]
    fn partial_unicode_submission_releases_only_delivered_key_downs() {
        let text = "🚀";
        let events: Vec<_> = crate::unicode_input::events(text.as_bytes())
            .map(|(unit, up)| {
                let flags = if up {
                    KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
                } else {
                    KEYEVENTF_UNICODE
                };
                keyboard_input(0, unit, flags)
            })
            .collect();
        let units: Vec<_> = text.encode_utf16().collect();
        let released = |events: &[INPUT]| -> Vec<u16> {
            events
                .iter()
                .map(|event| {
                    let keyboard = unsafe { event.Anonymous.ki };
                    assert_eq!(keyboard.dwFlags, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
                    keyboard.wScan
                })
                .collect()
        };
        for delivered in 0..=events.len() {
            let mut attempt = 0;
            let mut recovery = Vec::new();
            let result = submit_unicode(&events, |batch| {
                attempt += 1;
                if attempt == 1 {
                    assert_eq!(batch.len(), events.len());
                    Ok(delivered)
                } else {
                    recovery = released(batch);
                    Ok(batch.len())
                }
            });
            assert_eq!(result.is_ok(), delivered == events.len());
            assert_eq!(
                recovery,
                units[delivered.saturating_sub(units.len())..delivered.min(units.len())]
            );
        }
    }

    #[test]
    fn coalescing_preserves_other_touch_contacts_and_state_edges() {
        let report = |id: u32, event, position| {
            let mut data = [0u8; 36];
            data[..4].copy_from_slice(&32u32.to_be_bytes());
            data[4..8].copy_from_slice(&0x55000002u32.to_le_bytes());
            data[8] = event;
            data[12..16].copy_from_slice(&id.to_le_bytes());
            data[16] = position;
            PendingInput::from_slice(&data)
        };
        let mut pending = [
            report(1, 3, 10),
            report(2, 3, 20),
            report(1, 3, 30),
            report(1, 4, 40),
            report(1, 3, 50),
        ]
        .into();
        assert_eq!(next_input(&mut pending), Some(report(1, 3, 30)));
        assert_eq!(next_input(&mut pending), Some(report(2, 3, 20)));
        assert_eq!(next_input(&mut pending), Some(report(1, 4, 40)));
        assert_eq!(next_input(&mut pending), Some(report(1, 3, 50)));
        assert_eq!(next_input(&mut pending), None);
    }

    #[test]
    fn key_delivery_prefers_scan_codes_and_keeps_virtual_key_fallback() {
        let stroke = key_state::Stroke {
            code: 0xa3,
            release: true,
            synthetic: 0,
            packet_flags: 0,
            always_send_scancodes: false,
        };
        let normalized = unsafe { key(stroke.code, true, stroke).Anonymous.ki };
        assert_eq!((normalized.wVk.0, normalized.wScan), (0, 29));
        assert_eq!(
            normalized.dwFlags,
            KEYEVENTF_EXTENDEDKEY | KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP
        );
        let local = key_state::Stroke { packet_flags: 1, ..stroke };
        let fallback = unsafe { key(stroke.code, true, local).Anonymous.ki };
        assert_eq!((fallback.wVk.0, fallback.wScan), (0xa3, 0));
        assert_eq!(fallback.dwFlags, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP);

        let forced = key_state::Stroke { always_send_scancodes: true, ..local };
        let excluded = unsafe { key(0x13, false, forced).Anonymous.ki };
        assert_eq!((excluded.wVk.0, excluded.wScan), (0x13, 0));
        let excluded = unsafe { key(0x5b, false, forced).Anonymous.ki };
        assert_eq!((excluded.wVk.0, excluded.wScan), (0x5b, 0));
        assert_eq!(excluded.dwFlags, KEYEVENTF_EXTENDEDKEY);
    }

    #[test]
    #[ignore = "moves the physical cursor; requires an interactive secondary monitor"]
    fn absolute_input_stays_on_the_selected_monitor_including_letterbox_edges() {
        use windows_sys::Win32::{
            Foundation::POINT,
            UI::WindowsAndMessaging::{GetPhysicalCursorPos, SetPhysicalCursorPos},
        };
        let position = || {
            let mut p = POINT::default();
            assert_ne!(unsafe { GetPhysicalCursorPos(&mut p) }, 0);
            [p.x, p.y]
        };
        struct Restore([i32; 2]);
        impl Drop for Restore {
            fn drop(&mut self) {
                unsafe {
                    SetPhysicalCursorPos(self.0[0], self.0[1]);
                }
            }
        }
        let saved = Restore(position());
        let display = crate::display::active_displays()
            .into_iter()
            .find(|row| row["info"]["primary"] == false)
            .expect("requires a secondary monitor");
        let (_, selected) = crate::display::capture_target(display["device_id"].as_str(), None)
            .unwrap().unwrap();
        let desc = selected.desc;
        let mode = crate::display::current_mode(&desc.DeviceName).unwrap();
        let origin = unsafe { mode.Anonymous1.Anonymous2.dmPosition };
        let (w, h) = (mode.dmPelsWidth as i32, mode.dmPelsHeight as i32);
        let mut input = SessionInput::default();
        let packet = |x: i16, y: i16| {
            let mut p = [0; 18];
            p[..4].copy_from_slice(&14u32.to_be_bytes());
            p[4..8].copy_from_slice(&5u32.to_le_bytes());
            p[8..10].copy_from_slice(&x.to_be_bytes());
            p[10..12].copy_from_slice(&y.to_be_bytes());
            p[14..16].copy_from_slice(&1000i16.to_be_bytes());
            p[16..18].copy_from_slice(&1000i16.to_be_bytes());
            p
        };
        input.input(&packet(0, 0)).unwrap();
        assert_eq!(position(), saved.0, "input before capture must be ignored");
        input.target = Some(PointerTarget {
            monitor: desc.Monitor.0 as usize,
            video: [w as u32, 2 * h as u32],
        });
        // The encoded video has black bars covering its top and bottom quarters.
        for (x, y, px, py) in [
            (0, 0, 0, 0),
            (1000, 1000, w - 1, h - 1),
            (500, 500, w / 2, h / 2),
            (250, 125, w / 4, 0),
            (750, 875, 3 * w / 4, h - 1),
        ] {
            input.input(&packet(x, y)).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(50));
            let [a, b] = position();
            assert!((origin.x..origin.x + w).contains(&a) && (origin.y..origin.y + h).contains(&b));
            assert!(
                (a - origin.x - px).abs() <= 1 && (b - origin.y - py).abs() <= 1,
                "{x},{y} mapped to {a},{b}"
            );
        }
        let target = |height| PointerTarget {
            monitor: desc.Monitor.0 as usize,
            video: [w as u32, height],
        };
        input.select_target(target(h as u32)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let [x, y] = position();
        assert!((x - origin.x - 3 * w / 4).abs() <= 1 && (y - origin.y - 7 * h / 8).abs() <= 1);
        // Relative motion invalidates the saved absolute position. Selecting
        // another viewport must not pull a mouse back to an old touch location.
        let mut relative = [0; 12];
        relative[..4].copy_from_slice(&8u32.to_be_bytes());
        relative[4..8].copy_from_slice(&7u32.to_le_bytes());
        relative[8..10].copy_from_slice(&4i16.to_be_bytes());
        input.input(&relative).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let before = position();
        input.select_target(target(2 * h as u32)).unwrap();
        assert_eq!(position(), before);
    }
    #[test]
    fn only_authenticated_fresh_recovery_requests_reach_the_encoder() {
        use crate::video_control::VideoRequest;
        let key = [9; 16];
        let packet = |kind: u16, seq, payload: &[u8]| {
            let mut bytes = vec![0; 28 + payload.len()];
            bytes[24..26].copy_from_slice(&kind.to_le_bytes());
            bytes[26..28].copy_from_slice(&(payload.len() as u16).to_le_bytes());
            bytes[28..].copy_from_slice(payload);
            assert!(media_crypto::control(&key, false, true, seq, &mut bytes));
            bytes
        };
        let mut input = SessionInput::default();
        let idr = packet(0x0302, 5, &[0, 0]);
        let mut damaged = idr.clone();
        damaged[8] ^= 1;
        assert_eq!(input.receive(&key, &damaged).unwrap(), None);
        assert_eq!(
            input.receive(&key, &idr).unwrap(),
            Some(VideoRequest::Keyframe)
        );
        assert_eq!(input.receive(&key, &idr).unwrap(), None);
        let command = packet(0x55a0, 8, &[1, 0, 0, 0, 0x70, 0x17, 0, 0]);
        let mut damaged = command.clone();
        damaged[35] ^= 1;
        assert_eq!(input.receive(&key, &damaged).unwrap(), None);
        assert_eq!(
            input.receive(&key, &command).unwrap(),
            Some(VideoRequest::Extension { operation: 1, value: 6000 })
        );
        assert_eq!(input.receive(&key, &command).unwrap(), None);
        assert_eq!(
            input.receive(&key, &packet(0x0301, 6, &[0; 15])).unwrap(),
            None
        );
        let range = [(-2i64).to_le_bytes(), 42i64.to_le_bytes()].concat();
        assert_eq!(
            input.receive(&key, &packet(0x0301, 7, &range)).unwrap(),
            Some(VideoRequest::Invalidate {
                first: -2,
                last: 42
            })
        );
    }
    #[test]
    fn ascii_password_chars_map_to_scancode_press_and_release() {
        let lower = ascii_char_events_with_caps_lock('a', false)
            .expect("lowercase ASCII maps to scancodes");
        assert_eq!(lower.len(), 2);
        let upper = ascii_char_events_with_caps_lock('A', false)
            .expect("uppercase ASCII maps with Shift");
        assert_eq!(upper.len(), 4);
        let enter = ascii_char_events_with_caps_lock('\n', false)
            .expect("newline maps to Return");
        assert_eq!(enter.len(), 2);
        assert!(ascii_char_events_with_caps_lock('密', false).is_none());
    }

    #[test]
    fn ascii_password_chars_invert_shift_for_letters_when_caps_lock_on() {
        let lower = ascii_char_events_with_caps_lock('a', true)
            .expect("lowercase ASCII with Caps Lock ON needs Shift");
        assert_eq!(lower.len(), 4);
        let upper = ascii_char_events_with_caps_lock('A', true)
            .expect("uppercase ASCII with Caps Lock ON omits Shift");
        assert_eq!(upper.len(), 2);
        let digit = ascii_char_events_with_caps_lock('1', true)
            .expect("digits unaffected by Caps Lock");
        assert_eq!(digit.len(), 2);
        let symbol = ascii_char_events_with_caps_lock('!', true)
            .expect("shifted symbols unaffected by Caps Lock");
        assert_eq!(symbol.len(), 4);
        let enter = ascii_char_events_with_caps_lock('\n', true)
            .expect("newline unaffected by Caps Lock");
        assert_eq!(enter.len(), 2);
    }

    #[test]
    fn accepts_reordered_channels_once() {
        let mut seq = Sequences::default();
        for n in [0, 5, 4, 7, 6] {
            assert!(seq.accept(n));
            assert!(!seq.accept(n));
        }
        assert!(seq.accept(2000));
        assert!(!seq.accept(5));
        assert!(seq.accept(1999));
    }

    #[test]
    fn secure_desktop_skips_uipi_probe_and_keeps_counter_zero() {
        let mut input = SessionInput::default();
        input.desktop.secure_desktop = true;
        assert!(!input.probe_uipi_on_non_secure(Instant::now()));
    }

    #[test]
    fn uipi_broker_preference_routes_elevated_windows_when_configured() {
        // Secure desktop always prefers the SYSTEM broker.
        assert!(SessionInput::prefer_broker_for_uipi(true, false, false));
        assert!(SessionInput::prefer_broker_for_uipi(true, true, false));
        // Non-secure desktop routes via broker only when UIPI is detected and broker is configured.
        assert!(!SessionInput::prefer_broker_for_uipi(false, false, false));
        assert!(!SessionInput::prefer_broker_for_uipi(false, false, true));
        assert!(!SessionInput::prefer_broker_for_uipi(false, true, false));
        assert!(SessionInput::prefer_broker_for_uipi(false, true, true));
    }

    #[test]
    fn unicode_pacer_does_not_block_caller_and_preserves_order_and_cancels() {
        use std::sync::Mutex;
        static CAPTURED: Mutex<Vec<u16>> = Mutex::new(Vec::new());
        fn stub_inject(events: &[INPUT]) -> Result<usize> {
            let mut guard = CAPTURED.lock().unwrap();
            for ev in events {
                unsafe {
                    if ev.r#type == INPUT_KEYBOARD
                        && (ev.Anonymous.ki.dwFlags & KEYEVENTF_KEYUP) == KEYBD_EVENT_FLAGS(0)
                    {
                        guard.push(ev.Anonymous.ki.wScan);
                    }
                }
            }
            Ok(events.len())
        }

        CAPTURED.lock().unwrap().clear();
        let mut pacer = UnicodePacer::default();
        let start = Instant::now();
        // 8-char chunk would have slept 140ms synchronously; async dispatch must return immediately.
        pacer
            .dispatch("你好世界测试文本".as_bytes(), false, false, stub_inject)
            .unwrap();
        assert!(
            start.elapsed() < Duration::from_millis(50),
            "unicode dispatch blocked caller for {:?}",
            start.elapsed()
        );

        // Wait for worker to drain all 8 UTF-16 code units in order.
        let deadline = Instant::now() + Duration::from_secs(2);
        while pacer.has_pending() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let expected: Vec<u16> = "你好世界测试文本".encode_utf16().collect();
        assert_eq!(*CAPTURED.lock().unwrap(), expected);

        // Queue a 32-char string (~620ms) and immediately drop pacer: must cancel promptly.
        pacer
            .dispatch("abcdefghijklmnopqrstuvwxyz012345".as_bytes(), false, false, stub_inject)
            .unwrap();
        let drop_start = Instant::now();
        drop(pacer);
        assert!(
            drop_start.elapsed() < Duration::from_millis(100),
            "dropping UnicodePacer blocked for {:?}",
            drop_start.elapsed()
        );
    }

    fn unicode_packet(text: &str) -> Vec<u8> {
        let payload = text.as_bytes();
        let mut pkt = vec![0u8; 8 + payload.len()];
        pkt[..4].copy_from_slice(&((4 + payload.len()) as u32).to_be_bytes());
        pkt[4..8].copy_from_slice(&0x17u32.to_le_bytes());
        pkt[8..].copy_from_slice(payload);
        pkt
    }

    fn key_packet(vk: u16, release: bool) -> [u8; 14] {
        let mut pkt = [0u8; 14];
        keyboard::pl_write_key(&mut pkt, vk, if release { 4 } else { 3 }, 0, 0, false);
        pkt
    }

    #[test]
    fn unicode_followed_by_enter_preserves_order() {
        use std::sync::Mutex;
        #[derive(Debug, PartialEq, Eq)]
        enum Ev {
            Unicode(u16),
            Key { vk: u16, scan: u16, release: bool },
        }
        static CAPTURED: Mutex<Vec<Ev>> = Mutex::new(Vec::new());
        fn stub_inject(events: &[INPUT]) -> Result<usize> {
            let mut guard = CAPTURED.lock().unwrap();
            for ev in events {
                unsafe {
                    if ev.r#type == INPUT_KEYBOARD {
                        let ki = ev.Anonymous.ki;
                        let release = (ki.dwFlags & KEYEVENTF_KEYUP) != KEYBD_EVENT_FLAGS(0);
                        if (ki.dwFlags & KEYEVENTF_UNICODE) != KEYBD_EVENT_FLAGS(0) {
                            if !release {
                                guard.push(Ev::Unicode(ki.wScan));
                            }
                        } else {
                            guard.push(Ev::Key {
                                vk: ki.wVk.0,
                                scan: ki.wScan,
                                release,
                            });
                        }
                    }
                }
            }
            Ok(events.len())
        }

        CAPTURED.lock().unwrap().clear();
        let mut input = SessionInput::default();
        input.policy = policy::Policy::new(policy::Settings {
            keyboard: true,
            mouse: true,
            high_resolution_scrolling: true,
        });
        input.test_inject = Some(stub_inject);

        let start = Instant::now();
        input.input(&unicode_packet("abc")).unwrap();
        // Give the worker a moment to start pacing 'a' -> 'b', then send Enter.
        std::thread::sleep(Duration::from_millis(5));
        input.input(&key_packet(0x0D, false)).unwrap();
        input.input(&key_packet(0x0D, true)).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        while input.unicode_pacer.has_pending() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!input.unicode_pacer.has_pending());
        // 3 chars have 2x 20ms pacing intervals (~40ms); enqueuing Enter must not shorten pacing.
        assert!(
            start.elapsed() >= Duration::from_millis(30),
            "pacing was shortened to {:?}",
            start.elapsed()
        );

        let enter_scan = unsafe { MapVirtualKeyW(0x0D, MAPVK_VK_TO_VSC) as u16 };
        let expected_vk = if enter_scan != 0 { 0 } else { 0x0D };
        assert_eq!(
            *CAPTURED.lock().unwrap(),
            vec![
                Ev::Unicode('a' as u16),
                Ev::Unicode('b' as u16),
                Ev::Unicode('c' as u16),
                Ev::Key { vk: expected_vk, scan: enter_scan, release: false },
                Ev::Key { vk: expected_vk, scan: enter_scan, release: true },
            ]
        );
    }

    #[test]
    fn unicode_followed_by_backspace_preserves_order() {
        use std::sync::Mutex;
        #[derive(Debug, PartialEq, Eq)]
        enum Ev {
            Unicode(u16),
            Key { vk: u16, scan: u16, release: bool },
        }
        static CAPTURED: Mutex<Vec<Ev>> = Mutex::new(Vec::new());
        fn stub_inject(events: &[INPUT]) -> Result<usize> {
            let mut guard = CAPTURED.lock().unwrap();
            for ev in events {
                unsafe {
                    if ev.r#type == INPUT_KEYBOARD {
                        let ki = ev.Anonymous.ki;
                        let release = (ki.dwFlags & KEYEVENTF_KEYUP) != KEYBD_EVENT_FLAGS(0);
                        if (ki.dwFlags & KEYEVENTF_UNICODE) != KEYBD_EVENT_FLAGS(0) {
                            if !release {
                                guard.push(Ev::Unicode(ki.wScan));
                            }
                        } else {
                            guard.push(Ev::Key {
                                vk: ki.wVk.0,
                                scan: ki.wScan,
                                release,
                            });
                        }
                    }
                }
            }
            Ok(events.len())
        }

        CAPTURED.lock().unwrap().clear();
        let mut input = SessionInput::default();
        input.policy = policy::Policy::new(policy::Settings {
            keyboard: true,
            mouse: true,
            high_resolution_scrolling: true,
        });
        input.test_inject = Some(stub_inject);

        input.input(&unicode_packet("abc")).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        input.input(&key_packet(0x08, false)).unwrap();
        input.input(&key_packet(0x08, true)).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        while input.unicode_pacer.has_pending() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!input.unicode_pacer.has_pending());

        let bs_scan = unsafe { MapVirtualKeyW(0x08, MAPVK_VK_TO_VSC) as u16 };
        let expected_vk = if bs_scan != 0 { 0 } else { 0x08 };
        assert_eq!(
            *CAPTURED.lock().unwrap(),
            vec![
                Ev::Unicode('a' as u16),
                Ev::Unicode('b' as u16),
                Ev::Unicode('c' as u16),
                Ev::Key { vk: expected_vk, scan: bs_scan, release: false },
                Ev::Key { vk: expected_vk, scan: bs_scan, release: true },
            ]
        );
    }

    #[test]
    fn unicode_queue_cancels_on_recovery_and_release_held_input() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        fn stub_inject(events: &[INPUT]) -> Result<usize> {
            COUNT.fetch_add(events.len(), Ordering::SeqCst);
            Ok(events.len())
        }

        COUNT.store(0, Ordering::SeqCst);
        let mut input = SessionInput::default();
        input.policy = policy::Policy::new(policy::Settings {
            keyboard: true,
            mouse: true,
            high_resolution_scrolling: true,
        });
        input.test_inject = Some(stub_inject);

        input.input(&unicode_packet("abcdefghijklmnopqrstuvwxyz012345")).unwrap();
        assert!(input.unicode_pacer.has_pending());
        assert!(!input.input_result(Err(InputRejected.into())).unwrap());
        assert!(input.needs_recovery);
        let deadline = Instant::now() + Duration::from_millis(200);
        while input.unicode_pacer.has_pending() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!input.unicode_pacer.has_pending());

        input.input(&unicode_packet("abcdefghijklmnopqrstuvwxyz012345")).unwrap();
        assert!(input.unicode_pacer.has_pending());
        input.release_held_input().unwrap();
        let deadline = Instant::now() + Duration::from_millis(200);
        while input.unicode_pacer.has_pending() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!input.unicode_pacer.has_pending());
    }

    #[test]
    fn unicode_worker_injection_error_marks_session_for_recovery() {
        fn failing_inject(_events: &[INPUT]) -> Result<usize> {
            Ok(0)
        }

        let mut input = SessionInput::default();
        input.policy = policy::Policy::new(policy::Settings {
            keyboard: true,
            mouse: true,
            high_resolution_scrolling: true,
        });
        input.test_inject = Some(failing_inject);

        input.input(&unicode_packet("ab")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        while input.unicode_pacer.has_pending() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!input.unicode_pacer.has_pending());
        input.sync_worker_failures();
        assert!(input.needs_recovery);
    }

    #[test]
    fn unicode_pacer_queue_full_rejects_without_reordering() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static SYNC_FALLBACK_HIT: AtomicBool = AtomicBool::new(false);
        fn stub_inject(events: &[INPUT]) -> Result<usize> {
            // Only keyboard non-unicode strokes would indicate a synchronous out-of-order fallback.
            for ev in events {
                unsafe {
                    if ev.r#type == INPUT_KEYBOARD
                        && (ev.Anonymous.ki.dwFlags & KEYEVENTF_UNICODE) == KEYBD_EVENT_FLAGS(0)
                    {
                        SYNC_FALLBACK_HIT.store(true, Ordering::SeqCst);
                    }
                }
            }
            Ok(events.len())
        }

        SYNC_FALLBACK_HIT.store(false, Ordering::SeqCst);
        let mut pacer = UnicodePacer::default();
        pacer
            .dispatch("abcdefghijklmnopqrstuvwxyz".as_bytes(), false, false, stub_inject)
            .unwrap();
        // Fill the follow-up queue up to MAX_QUEUED_FOLLOWUP_EVENTS.
        let stroke = key_state::Stroke {
            code: 0x0D,
            release: false,
            synthetic: 0,
            packet_flags: 0,
            always_send_scancodes: true,
        };
        let mut rejected = false;
        for _ in 0..=(UnicodePacer::MAX_QUEUED_FOLLOWUP_EVENTS + 4) {
            if let Err(err) = pacer.enqueue_keyboard(stroke, false, stub_inject) {
                assert!(err.is::<InputRejected>());
                rejected = true;
                break;
            }
        }
        assert!(rejected, "expected InputRejected when worker queue is full");
        assert!(
            !SYNC_FALLBACK_HIT.load(Ordering::SeqCst),
            "queue overflow must not inject synchronously ahead of queued tasks"
        );
        pacer.cancel_pending();
    }

    #[test]
    fn relative_mouse_move_preserves_order_behind_pending_unicode() {
        use std::sync::Mutex;
        #[derive(Debug, PartialEq, Eq)]
        enum Ev {
            Unicode(u16),
            RelMove(i32, i32),
        }
        static CAPTURED: Mutex<Vec<Ev>> = Mutex::new(Vec::new());
        fn stub_inject(events: &[INPUT]) -> Result<usize> {
            let mut guard = CAPTURED.lock().unwrap();
            for ev in events {
                unsafe {
                    if ev.r#type == INPUT_KEYBOARD {
                        let ki = ev.Anonymous.ki;
                        let release = (ki.dwFlags & KEYEVENTF_KEYUP) != KEYBD_EVENT_FLAGS(0);
                        if (ki.dwFlags & KEYEVENTF_UNICODE) != KEYBD_EVENT_FLAGS(0) && !release {
                            guard.push(Ev::Unicode(ki.wScan));
                        }
                    } else if ev.r#type == INPUT_MOUSE {
                        let mi = ev.Anonymous.mi;
                        guard.push(Ev::RelMove(mi.dx, mi.dy));
                    }
                }
            }
            Ok(events.len())
        }

        CAPTURED.lock().unwrap().clear();
        let mut input = SessionInput::default();
        input.policy = policy::Policy::new(policy::Settings {
            keyboard: true,
            mouse: true,
            high_resolution_scrolling: true,
        });
        input.test_inject = Some(stub_inject);

        input.input(&unicode_packet("abc")).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        let mut relative = [0u8; 12];
        relative[..4].copy_from_slice(&8u32.to_be_bytes());
        relative[4..8].copy_from_slice(&7u32.to_le_bytes());
        relative[8..10].copy_from_slice(&12i16.to_be_bytes());
        relative[10..12].copy_from_slice(&(-7i16).to_be_bytes());
        input.input(&relative).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        while input.unicode_pacer.has_pending() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!input.unicode_pacer.has_pending());
        assert_eq!(
            *CAPTURED.lock().unwrap(),
            vec![
                Ev::Unicode('a' as u16),
                Ev::Unicode('b' as u16),
                Ev::Unicode('c' as u16),
                Ev::RelMove(12, -7),
            ]
        );
    }

    #[test]
    fn kbm_switch_from_releases_previous_session_held_keys_and_buttons_before_new_input() {
        use std::sync::Mutex;
        #[derive(Debug, PartialEq, Eq)]
        enum Ev {
            Key { scan: u16, vk: u16, release: bool },
            MouseLeft { release: bool },
        }
        static CAPTURED: Mutex<Vec<Ev>> = Mutex::new(Vec::new());
        fn stub_inject(events: &[INPUT]) -> Result<usize> {
            let mut guard = CAPTURED.lock().unwrap();
            for ev in events {
                unsafe {
                    if ev.r#type == INPUT_KEYBOARD {
                        let ki = ev.Anonymous.ki;
                        guard.push(Ev::Key {
                            scan: ki.wScan,
                            vk: ki.wVk.0,
                            release: (ki.dwFlags & KEYEVENTF_KEYUP) != KEYBD_EVENT_FLAGS(0),
                        });
                    } else if ev.r#type == INPUT_MOUSE {
                        let flags = ev.Anonymous.mi.dwFlags;
                        if (flags & MOUSEEVENTF_LEFTDOWN) != MOUSE_EVENT_FLAGS(0) {
                            guard.push(Ev::MouseLeft { release: false });
                        }
                        if (flags & MOUSEEVENTF_LEFTUP) != MOUSE_EVENT_FLAGS(0) {
                            guard.push(Ev::MouseLeft { release: true });
                        }
                    }
                }
            }
            Ok(events.len())
        }

        CAPTURED.lock().unwrap().clear();
        let shared_arbiter = Arc::new(Mutex::new(InputArbiter::new(
            input_arbiter::KbmMode::ImplicitLease {
                timeout: Duration::from_millis(30),
            },
        )));

        let make_session = |arbiter: Arc<Mutex<InputArbiter>>| {
            let mut input = SessionInput::default();
            input.policy = policy::Policy::new(policy::Settings {
                keyboard: true,
                mouse: true,
                high_resolution_scrolling: true,
            });
            input.test_inject = Some(stub_inject);
            input.test_arbiter = Some(arbiter);
            input
        };

        let mut session_a = make_session(Arc::clone(&shared_arbiter));
        let mut session_b = make_session(Arc::clone(&shared_arbiter));
        session_b.set_primary(false);
        session_b.locked_abs_anchor = Some(([100, 100], [1920, 1080]));

        // Session A holds Shift (0x10 -> mapped to Left Shift 0xA0) and LMB (button 1).
        session_a.input(&key_packet(0x10, false)).unwrap();
        let lmb_down = [0, 0, 0, 5, 8, 0, 0, 0, 1];
        session_a.input(&lmb_down).unwrap();
        assert_eq!(CAPTURED.lock().unwrap().len(), 2);

        // Within lease window, Session B's key press is denied.
        session_b.input(&key_packet(0x41, false)).unwrap();
        assert_eq!(CAPTURED.lock().unwrap().len(), 2);

        // Wait for the 30ms lease to expire, then Session B presses 'A' (0x41).
        std::thread::sleep(Duration::from_millis(45));
        session_b.input(&key_packet(0x41, false)).unwrap();
        assert_eq!(session_b.locked_abs_anchor, None);

        let shift_scan = unsafe { MapVirtualKeyW(0xA0, MAPVK_VK_TO_VSC) as u16 };
        let a_scan = unsafe { MapVirtualKeyW(0x41, MAPVK_VK_TO_VSC) as u16 };
        let expected_shift_vk = if shift_scan != 0 { 0 } else { 0xA0 };
        let expected_a_vk = if a_scan != 0 { 0 } else { 0x41 };

        // Before Session B's 'A' down is injected, Session A's Shift up and LMB up MUST be emitted.
        assert_eq!(
            *CAPTURED.lock().unwrap(),
            vec![
                Ev::Key { scan: shift_scan, vk: expected_shift_vk, release: false },
                Ev::MouseLeft { release: false },
                Ev::Key { scan: shift_scan, vk: expected_shift_vk, release: true },
                Ev::MouseLeft { release: true },
                Ev::Key { scan: a_scan, vk: expected_a_vk, release: false },
            ]
        );

        // Dropping revoked Session A must NOT emit duplicate Shift up or LMB up.
        drop(session_a);
        assert_eq!(CAPTURED.lock().unwrap().len(), 5);
    }

    #[test]
    fn control_silence_stops_key_repeat_at_450ms_and_releases_held_inputs_at_1500ms() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Ev {
            Key { release: bool },
            MouseLeft { release: bool },
        }
        static EVENTS: Mutex<Vec<Ev>> = Mutex::new(Vec::new());
        fn stub_inject(events: &[INPUT]) -> Result<usize> {
            let mut guard = EVENTS.lock().unwrap();
            for ev in events {
                unsafe {
                    if ev.r#type == INPUT_KEYBOARD {
                        let ki = ev.Anonymous.ki;
                        guard.push(Ev::Key {
                            release: (ki.dwFlags & KEYEVENTF_KEYUP) != KEYBD_EVENT_FLAGS(0),
                        });
                    } else if ev.r#type == INPUT_MOUSE {
                        let flags = ev.Anonymous.mi.dwFlags;
                        if (flags & MOUSEEVENTF_LEFTDOWN) != MOUSE_EVENT_FLAGS(0) {
                            guard.push(Ev::MouseLeft { release: false });
                        }
                        if (flags & MOUSEEVENTF_LEFTUP) != MOUSE_EVENT_FLAGS(0) {
                            guard.push(Ev::MouseLeft { release: true });
                        }
                    }
                }
            }
            Ok(events.len())
        }

        EVENTS.lock().unwrap().clear();
        let mut session = SessionInput::default();
        session.policy = policy::Policy::new(policy::Settings {
            keyboard: true,
            mouse: true,
            high_resolution_scrolling: true,
        });
        session.keys = key_state::Keyboard::new(key_state::Settings::read(
            "key_repeat_delay=40\nkey_repeat_frequency=50",
        ));
        session.test_inject = Some(stub_inject);

        let make_key_pkt = |vk: u8, release: bool| -> [u8; 14] {
            let mut p = [0u8; 14];
            p[..4].copy_from_slice(&10u32.to_be_bytes());
            p[4..8].copy_from_slice(&(if release { 4u32 } else { 3u32 }).to_le_bytes());
            p[9..11].copy_from_slice(&u16::from(vk).to_le_bytes());
            p
        };

        // Hold W (0x57) and LMB (1) while control keepalive is fresh.
        session.last_control_packet_at = Some(Instant::now());
        session.input(&make_key_pkt(0x57, false)).unwrap();
        session.input(&[0, 0, 0, 5, 8, 0, 0, 0, 1]).unwrap();
        std::thread::sleep(Duration::from_millis(55));
        session.last_control_packet_at = Some(Instant::now());
        session.poll_keyboard().unwrap();
        let count_while_alive = EVENTS.lock().unwrap().len();
        assert!(count_while_alive >= 3, "expected repeat while control is alive");

        // Simulate sudden Wi-Fi drop: control silent for 500ms -> repeat MUST stop immediately!
        session.last_control_packet_at = Some(Instant::now() - Duration::from_millis(500));
        std::thread::sleep(Duration::from_millis(30));
        session.poll_keyboard().unwrap();
        assert_eq!(
            EVENTS.lock().unwrap().len(),
            count_while_alive,
            "auto-repeat must stop once control channel goes silent >= 450ms"
        );

        // After 1550ms of control silence, held W and LMB must be proactively released.
        session.last_control_packet_at = Some(Instant::now() - Duration::from_millis(1550));
        session.poll_keyboard().unwrap();
        let evs = EVENTS.lock().unwrap().clone();
        assert!(evs.contains(&Ev::Key { release: true }));
        assert!(evs.contains(&Ev::MouseLeft { release: true }));
        assert!(session.keys.releases().next().is_none());
        assert!(session.buttons.held().next().is_none());
    }

    #[test]
    fn unicode_pacer_flushes_queued_releases_on_drop_and_session_switch() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Ev {
            Unicode { up: bool },
            Key { scan: u16, vk: u16, release: bool },
            MouseLeft { release: bool },
        }
        static PACER_EVENTS: Mutex<Vec<Ev>> = Mutex::new(Vec::new());
        fn stub_inject(events: &[INPUT]) -> Result<usize> {
            let mut guard = PACER_EVENTS.lock().unwrap();
            for ev in events {
                unsafe {
                    if ev.r#type == INPUT_KEYBOARD {
                        let ki = ev.Anonymous.ki;
                        let is_up = (ki.dwFlags & KEYEVENTF_KEYUP) != KEYBD_EVENT_FLAGS(0);
                        if (ki.dwFlags & KEYEVENTF_UNICODE) != KEYBD_EVENT_FLAGS(0) {
                            guard.push(Ev::Unicode { up: is_up });
                        } else {
                            guard.push(Ev::Key {
                                scan: ki.wScan,
                                vk: ki.wVk.0,
                                release: is_up,
                            });
                        }
                    } else if ev.r#type == INPUT_MOUSE {
                        let flags = ev.Anonymous.mi.dwFlags;
                        if (flags & MOUSEEVENTF_LEFTDOWN) != MOUSE_EVENT_FLAGS(0) {
                            guard.push(Ev::MouseLeft { release: false });
                        }
                        if (flags & MOUSEEVENTF_LEFTUP) != MOUSE_EVENT_FLAGS(0) {
                            guard.push(Ev::MouseLeft { release: true });
                        }
                    }
                }
            }
            Ok(events.len())
        }

        let make_key_pkt = |vk: u8, release: bool| -> [u8; 14] {
            let mut p = [0u8; 14];
            p[..4].copy_from_slice(&10u32.to_be_bytes());
            p[4..8].copy_from_slice(&(if release { 4u32 } else { 3u32 }).to_le_bytes());
            p[9..11].copy_from_slice(&u16::from(vk).to_le_bytes());
            p
        };
        let make_unicode_pkt = |text: &str| -> Vec<u8> {
            let bytes = text.as_bytes();
            let mut pkt = Vec::with_capacity(8 + bytes.len());
            pkt.extend_from_slice(&((4 + bytes.len()) as u32).to_be_bytes());
            pkt.extend_from_slice(&0x17u32.to_le_bytes());
            pkt.extend_from_slice(bytes);
            pkt
        };

        // Case 1: Hold Ctrl & LMB BEFORE Unicode, start multi-char Unicode pacing ("测试中文输入字符串"),
        // then release Ctrl & LMB (queued into UnicodePacer!) and immediately drop SessionInput.
        PACER_EVENTS.lock().unwrap().clear();
        let mut s1 = SessionInput::default();
        s1.policy = policy::Policy::new(policy::Settings {
            keyboard: true,
            mouse: true,
            high_resolution_scrolling: true,
        });
        s1.test_inject = Some(stub_inject);

        s1.input(&make_key_pkt(0x11, false)).unwrap(); // Ctrl down (injected immediately)
        s1.input(&[0, 0, 0, 5, 8, 0, 0, 0, 1]).unwrap(); // LMB down (injected immediately)
        s1.input(&make_unicode_pkt("测试中文输入字符串一二三四五六")).unwrap();
        assert!(s1.unicode_pacer.has_pending());
        s1.input(&make_key_pkt(0x11, true)).unwrap(); // Ctrl up (queued in UnicodePacer, removed from s1.keys.held!)
        s1.input(&[0, 0, 0, 5, 9, 0, 0, 0, 1]).unwrap(); // LMB up (queued in UnicodePacer, removed from s1.buttons.held!)
        drop(s1);

        let ctrl_scan = unsafe { MapVirtualKeyW(0xA2, MAPVK_VK_TO_VSC) as u16 };
        let expected_ctrl_vk = if ctrl_scan != 0 { 0 } else { 0xA2 };
        let evs1 = PACER_EVENTS.lock().unwrap().clone();
        assert!(
            evs1.contains(&Ev::Key {
                scan: ctrl_scan,
                vk: expected_ctrl_vk,
                release: true,
            }),
            "Ctrl release queued in UnicodePacer must be flushed on SessionInput::drop: {evs1:?}"
        );
        assert!(
            evs1.contains(&Ev::MouseLeft { release: true }),
            "LMB release queued in UnicodePacer must be flushed on SessionInput::drop: {evs1:?}"
        );

        // Case 2: Same queued Ctrl/LMB release, then Session 2 takes over KBM via SwitchFrom!
        PACER_EVENTS.lock().unwrap().clear();
        let shared_arb = Arc::new(Mutex::new(InputArbiter::new(
            input_arbiter::KbmMode::ImplicitLease {
                timeout: Duration::from_millis(20),
            },
        )));
        let mut sa = SessionInput::default();
        sa.policy = policy::Policy::new(policy::Settings {
            keyboard: true,
            mouse: true,
            high_resolution_scrolling: true,
        });
        sa.test_inject = Some(stub_inject);
        sa.test_arbiter = Some(Arc::clone(&shared_arb));

        let mut sb = SessionInput::default();
        sb.policy = policy::Policy::new(policy::Settings {
            keyboard: true,
            mouse: true,
            high_resolution_scrolling: true,
        });
        sb.test_inject = Some(stub_inject);
        sb.test_arbiter = Some(Arc::clone(&shared_arb));

        sa.input(&make_key_pkt(0x11, false)).unwrap();
        sa.input(&[0, 0, 0, 5, 8, 0, 0, 0, 1]).unwrap();
        sa.input(&make_unicode_pkt("测试中文输入字符串一二三四五六七八九十")).unwrap();
        sa.input(&make_key_pkt(0x11, true)).unwrap();
        sa.input(&[0, 0, 0, 5, 9, 0, 0, 0, 1]).unwrap();

        std::thread::sleep(Duration::from_millis(30));
        sb.input(&make_key_pkt(0x41, false)).unwrap(); // Triggers SwitchFrom(sa) -> release_previous_session_held

        let evs2 = PACER_EVENTS.lock().unwrap().clone();
        assert!(
            evs2.contains(&Ev::Key {
                scan: ctrl_scan,
                vk: expected_ctrl_vk,
                release: true,
            }),
            "Ctrl release queued in UnicodePacer must be flushed on SwitchFrom: {evs2:?}"
        );
        assert!(
            evs2.contains(&Ev::MouseLeft { release: true }),
            "LMB release queued in UnicodePacer must be flushed on SwitchFrom: {evs2:?}"
        );
        drop(sb);
        drop(sa);
    }
}
