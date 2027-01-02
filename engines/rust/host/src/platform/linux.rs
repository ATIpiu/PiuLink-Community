use std::{
    env,
    ffi::{c_char, c_int, c_uint, c_ulong, c_void, CStr, CString},
    fs,
    io::{Read, Write},
    mem::transmute,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};

use super::{DisplayInfo, HostPlatformBackend, InputSink, VideoCaptureRequest, VideoCodec};

#[derive(Default)]
pub struct LinuxHostBackend;

static ENCODER_SETTINGS: OnceLock<(String, u32)> = OnceLock::new();

pub(crate) fn configure_encoder(name: String, limit_kbps: Option<u32>) {
    let limit = limit_kbps.filter(|v| (500..=500_000).contains(v)).unwrap_or(500_000);
    let _ = ENCODER_SETTINGS.set((name, limit));
}

pub(crate) fn bitrate_limit() -> u32 {
    ENCODER_SETTINGS.get().map_or(500_000, |(_, limit)| *limit)
}

const RTLD_LAZY: c_int = 1;
const RTLD_LOCAL: c_int = 0;

#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

#[allow(non_snake_case)]
struct LibX11Test {
    XOpenDisplay: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    XCloseDisplay: unsafe extern "C" fn(*mut c_void) -> c_int,
    XDefaultScreen: unsafe extern "C" fn(*mut c_void) -> c_int,
    XDisplayWidth: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    XDisplayHeight: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    XStringToKeysym: unsafe extern "C" fn(*const c_char) -> c_ulong,
    XKeysymToKeycode: unsafe extern "C" fn(*mut c_void, c_ulong) -> u8,
    XFlush: unsafe extern "C" fn(*mut c_void) -> c_int,
    XSetErrorHandler:
        unsafe extern "C" fn(Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int>) -> *mut c_void,
    XTestFakeRelativeMotionEvent: unsafe extern "C" fn(*mut c_void, c_int, c_int, c_ulong) -> c_int,
    XTestFakeMotionEvent: unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int, c_ulong) -> c_int,
    XTestFakeButtonEvent: unsafe extern "C" fn(*mut c_void, c_uint, c_int, c_ulong) -> c_int,
    XTestFakeKeyEvent: unsafe extern "C" fn(*mut c_void, c_uint, c_int, c_ulong) -> c_int,
}

static X11_ERROR_COUNT: AtomicU64 = AtomicU64::new(0);

unsafe extern "C" fn piulink_x11_error_handler(_dpy: *mut c_void, _ev: *mut c_void) -> c_int {
    X11_ERROR_COUNT.fetch_add(1, Ordering::Relaxed);
    0
}

unsafe impl Send for LibX11Test {}
unsafe impl Sync for LibX11Test {}

fn libx11_test() -> Option<&'static LibX11Test> {
    static LIB: OnceLock<Option<LibX11Test>> = OnceLock::new();
    LIB.get_or_init(|| unsafe {
        struct DlGuard(*mut c_void);
        impl DlGuard {
            fn disarm(&mut self) -> *mut c_void {
                let p = self.0;
                self.0 = std::ptr::null_mut();
                p
            }
        }
        impl Drop for DlGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe {
                        let _ = dlclose(self.0);
                    }
                }
            }
        }
        let mut x11_guard = DlGuard(dlopen(c"libX11.so.6".as_ptr(), RTLD_LAZY | RTLD_LOCAL));
        if x11_guard.0.is_null() {
            return None;
        }
        let mut xtst_guard = DlGuard(dlopen(c"libXtst.so.6".as_ptr(), RTLD_LAZY | RTLD_LOCAL));
        if xtst_guard.0.is_null() {
            return None;
        }
        macro_rules! sym {
            ($lib:expr, $name:literal) => {{
                let p = dlsym($lib, $name.as_ptr());
                if p.is_null() {
                    return None;
                }
                transmute(p)
            }};
        }
        let loaded = LibX11Test {
            XOpenDisplay: sym!(x11_guard.0, c"XOpenDisplay"),
            XCloseDisplay: sym!(x11_guard.0, c"XCloseDisplay"),
            XDefaultScreen: sym!(x11_guard.0, c"XDefaultScreen"),
            XDisplayWidth: sym!(x11_guard.0, c"XDisplayWidth"),
            XDisplayHeight: sym!(x11_guard.0, c"XDisplayHeight"),
            XStringToKeysym: sym!(x11_guard.0, c"XStringToKeysym"),
            XKeysymToKeycode: sym!(x11_guard.0, c"XKeysymToKeycode"),
            XFlush: sym!(x11_guard.0, c"XFlush"),
            XSetErrorHandler: sym!(x11_guard.0, c"XSetErrorHandler"),
            XTestFakeRelativeMotionEvent: sym!(xtst_guard.0, c"XTestFakeRelativeMotionEvent"),
            XTestFakeMotionEvent: sym!(xtst_guard.0, c"XTestFakeMotionEvent"),
            XTestFakeButtonEvent: sym!(xtst_guard.0, c"XTestFakeButtonEvent"),
            XTestFakeKeyEvent: sym!(xtst_guard.0, c"XTestFakeKeyEvent"),
        };
        let _ = x11_guard.disarm();
        let _ = xtst_guard.disarm();
        Some(loaded)
    })
    .as_ref()
}

/// The X11 supervisor atomically replaces this six-number record after an
/// approved display selection. Never interpolate a remote ID into a pipeline.
pub(super) fn x11_region() -> Option<[u32; 6]> {
    let path = env::var_os("PIULINK_X11_REGION")?;
    let mut bytes = [0; 128];
    let n = fs::File::open(path).ok()?.read(&mut bytes).ok()?;
    let region @ [x, y, w, h, width, height]: [u32; 6] = serde_json::from_slice(&bytes[..n]).ok()?;
    (w > 0 && h > 0 && width.max(height) <= 32768
        && x.checked_add(w)? <= width && y.checked_add(h)? <= height).then_some(region)
}

fn map_x11_pointer(
    pos: [i16; 2], reference: [i16; 2], desktop: [u32; 2], video: [u32; 2], region: Option<[u32; 6]>,
) -> [u32; 2] {
    let [x, y, w, h, _, _] = region.filter(|r| r[4..] == desktop)
        .unwrap_or([0, 0, desktop[0], desktop[1], 0, 0]);
    let scale = (f64::from(video[0]) / f64::from(w)).min(f64::from(video[1]) / f64::from(h));
    [x + map_abs_axis(pos[0], reference[0], w, video[0], scale),
     y + map_abs_axis(pos[1], reference[1], h, video[1], scale)]
}

#[test]
fn x11_pointer_follows_selected_monitor_and_letterboxing() {
    let map = |pos| map_x11_pointer(pos, [1920, 1080], [2560, 720], [1920, 1080],
        Some([1280, 0, 1280, 720, 2560, 720]));
    assert_eq!(map([960, 540]), [1920, 360]);
    assert_eq!(map([1920, 1080]), [2559, 719]);
    assert_eq!(map([0, 0]), [1280, 0]);
}

fn map_abs_axis(value: i16, extent: i16, source: u32, frame: u32, scale: f64) -> u32 {
    let source_f = f64::from(source);
    let frame_f = f64::from(frame);
    let padding = (frame_f - source_f * scale).max(0.0) * 0.5;
    let coordinate = f64::from(value) * frame_f / f64::from(extent);
    ((coordinate - padding) / scale)
        .round()
        .clamp(0.0, (source_f - 1.0).max(0.0)) as u32
}

/// Pure-Rust XTest input sink using runtime `dlopen("libX11.so.6")` + `dlopen("libXtst.so.6")`.
/// Replaces both `apps/linux-host/input/x11-input.c` and external `xdotool` spawning.
/// Includes Wayland lock-state gating and an X11 error circuit breaker so locked Xwayland
/// sessions never trigger D-Bus `Session creation inhibited` error storms.
struct DirectXTestInput {
    lib: &'static LibX11Test,
    display: *mut c_void,
    screen: c_int,
    desktop: [u32; 2],
    video: [u32; 2],
    wayland_mode: bool,
    last_lock_check: Option<Instant>,
    cached_locked: bool,
    warned_blocked: bool,
    error_streak: u32,
    muted_until: Option<Instant>,
}

// `DirectXTestInput` owns its private `Display*` connection and is only accessed via `&mut self`.
unsafe impl Send for DirectXTestInput {}

impl DirectXTestInput {
    fn try_open(display_name: &str, video: [u32; 2], wayland_mode: bool) -> Option<Self> {
        let lib = libx11_test()?;
        unsafe {
            (lib.XSetErrorHandler)(Some(piulink_x11_error_handler));
        }
        let name_c = if display_name.is_empty() {
            None
        } else {
            CString::new(display_name).ok()
        };
        let ptr = name_c.as_ref().map_or(null(), |c| c.as_ptr());
        let display = unsafe { (lib.XOpenDisplay)(ptr) };
        if display.is_null() {
            return None;
        }
        let screen = unsafe { (lib.XDefaultScreen)(display) };
        let w = unsafe { (lib.XDisplayWidth)(display, screen) };
        let h = unsafe { (lib.XDisplayHeight)(display, screen) };
        let desktop = [w.max(1) as u32, h.max(1) as u32];
        Some(Self {
            lib,
            display,
            screen,
            desktop,
            video,
            wayland_mode,
            last_lock_check: None,
            cached_locked: false,
            warned_blocked: false,
            error_streak: 0,
            muted_until: None,
        })
    }

    fn allow_event(&mut self) -> bool {
        let now = Instant::now();
        if self.muted_until.is_some_and(|until| now < until) {
            return false;
        }
        if self.wayland_mode {
            let need_refresh = self
                .last_lock_check
                .map_or(true, |prev| now.saturating_duration_since(prev) >= Duration::from_secs(2));
            if need_refresh {
                self.cached_locked = super::linux_unlock::is_screen_locked();
                self.last_lock_check = Some(now);
            }
            if self.cached_locked {
                if !self.warned_blocked {
                    self.warned_blocked = true;
                    eprintln!(
                        "[piulink-linux] Wayland 输入受阻：当前桌面已锁屏，已暂停 XTest 回退以避免 Xwayland/D-Bus 错误风暴（请先解锁主机或授予 RemoteDesktop 权限）"
                    );
                }
                return false;
            }
        }
        true
    }

    fn finish_call(&mut self, errors_before: u64) {
        let errors_after = X11_ERROR_COUNT.load(Ordering::Relaxed);
        if errors_after > errors_before {
            self.error_streak = self.error_streak.saturating_add(1);
            if self.error_streak >= 3 {
                self.muted_until = Some(Instant::now() + Duration::from_secs(15));
                if !self.warned_blocked {
                    self.warned_blocked = true;
                    eprintln!(
                        "[piulink-linux] XTest 输入连续失败，已自动熔断 15 秒以避免 D-Bus/X11 错误刷屏（Wayland 下请授予 RemoteDesktop 权限或配置 /dev/uinput 写权限）"
                    );
                }
            }
        } else {
            self.error_streak = 0;
        }
    }
}

impl Drop for DirectXTestInput {
    fn drop(&mut self) {
        if !self.display.is_null() {
            unsafe {
                (self.lib.XFlush)(self.display);
                (self.lib.XCloseDisplay)(self.display);
            }
            self.display = std::ptr::null_mut();
        }
    }
}

/// Linux desktop IMs (GTK and IBus) accept Unicode code points via
/// Ctrl+Shift+U. Send only hexadecimal digits, without touching the user's
/// clipboard or exposing the payload in process arguments.
fn type_unicode(sink: &mut dyn InputSink, text: &str) -> bool {
    if text.is_empty() || text.len() > 1024 || text.contains('\0') {
        return false;
    }
    for ch in text.chars() {
        sink.key_event(0x11, true);
        sink.key_event(0x10, true);
        sink.key_event(0x55, true);
        sink.key_event(0x55, false);
        sink.key_event(0x10, false);
        sink.key_event(0x11, false);
        for digit in format!("{:X}", ch as u32).bytes() {
            sink.key_event(u16::from(digit), true);
            sink.key_event(u16::from(digit), false);
        }
        sink.key_event(0x20, true);
        sink.key_event(0x20, false);
    }
    true
}

impl InputSink for DirectXTestInput {
    fn mouse_move_rel(&mut self, dx: i16, dy: i16) {
        if !self.allow_event() {
            return;
        }
        let before = X11_ERROR_COUNT.load(Ordering::Relaxed);
        unsafe {
            (self.lib.XTestFakeRelativeMotionEvent)(
                self.display,
                c_int::from(dx),
                c_int::from(dy),
                0,
            );
            (self.lib.XFlush)(self.display);
        }
        self.finish_call(before);
    }

    fn mouse_move_abs(&mut self, x: i16, y: i16, ref_w: i16, ref_h: i16) {
        if ref_w <= 0 || ref_h <= 0 || !self.allow_event() {
            return;
        }
        let [abs_x, abs_y] = map_x11_pointer(
            [x, y], [ref_w, ref_h], self.desktop, self.video, x11_region(),
        ).map(|v| v as c_int);
        let before = X11_ERROR_COUNT.load(Ordering::Relaxed);
        unsafe {
            (self.lib.XTestFakeMotionEvent)(self.display, self.screen, abs_x, abs_y, 0);
            (self.lib.XFlush)(self.display);
        }
        self.finish_call(before);
    }

    fn mouse_button(&mut self, down: bool, button: u8) {
        if !self.allow_event() {
            return;
        }
        let xbtn: c_uint = match button {
            1 => 1,
            2 => 2,
            3 => 3,
            4 => 8,
            5 => 9,
            _ => 1,
        };
        let before = X11_ERROR_COUNT.load(Ordering::Relaxed);
        unsafe {
            (self.lib.XTestFakeButtonEvent)(self.display, xbtn, c_int::from(down), 0);
            (self.lib.XFlush)(self.display);
        }
        self.finish_call(before);
    }

    fn mouse_scroll(&mut self, clicks: i16) {
        if clicks == 0 || !self.allow_event() {
            return;
        }
        let clamped = clicks.clamp(-64, 64);
        let xbtn: c_uint = if clamped > 0 { 4 } else { 5 };
        let before = X11_ERROR_COUNT.load(Ordering::Relaxed);
        for _ in 0..clamped.unsigned_abs() {
            unsafe {
                (self.lib.XTestFakeButtonEvent)(self.display, xbtn, 1, 0);
                (self.lib.XTestFakeButtonEvent)(self.display, xbtn, 0, 0);
            }
        }
        unsafe {
            (self.lib.XFlush)(self.display);
        }
        self.finish_call(before);
    }

    fn mouse_scroll_horizontal(&mut self, clicks: i16) {
        if clicks == 0 || !self.allow_event() {
            return;
        }
        let clamped = clicks.clamp(-64, 64);
        let xbtn: c_uint = if clamped > 0 { 7 } else { 6 };
        let before = X11_ERROR_COUNT.load(Ordering::Relaxed);
        for _ in 0..clamped.unsigned_abs() {
            unsafe {
                (self.lib.XTestFakeButtonEvent)(self.display, xbtn, 1, 0);
                (self.lib.XTestFakeButtonEvent)(self.display, xbtn, 0, 0);
            }
        }
        unsafe {
            (self.lib.XFlush)(self.display);
        }
        self.finish_call(before);
    }

    fn input_text(&mut self, text: &str) -> bool {
        type_unicode(self, text)
    }

    fn key_event(&mut self, vk_code: u16, down: bool) {
        if !self.allow_event() {
            return;
        }
        let Some(keysym_name) = super::linux_keysym::vk_to_x11_keysym(vk_code) else {
            return;
        };
        let Ok(name_c) = CString::new(keysym_name) else {
            return;
        };
        let before = X11_ERROR_COUNT.load(Ordering::Relaxed);
        unsafe {
            let keysym = (self.lib.XStringToKeysym)(name_c.as_ptr());
            if keysym == 0 {
                return;
            }
            let keycode = (self.lib.XKeysymToKeycode)(self.display, keysym);
            if keycode == 0 {
                return;
            }
            (self.lib.XTestFakeKeyEvent)(
                self.display,
                c_uint::from(keycode),
                c_int::from(down),
                0,
            );
            (self.lib.XFlush)(self.display);
        }
        self.finish_call(before);
    }
}

/// Fallback `xdotool` input sink when direct X11/XTest `dlopen` is unavailable.
struct LinuxXdotoolInput {
    display: String,
    video: [u32; 2],
    desktop: Option<[u32; 2]>,
    worker: Option<Child>,
    stdin: Option<ChildStdin>,
    retry_at: Option<std::time::Instant>,
    spawn_failures: u32,
}

impl LinuxXdotoolInput {
    fn new(display: String, video: [u32; 2]) -> Self {
        let mut this = Self {
            desktop: None,
            display,
            video,
            worker: None,
            stdin: None,
            retry_at: None,
            spawn_failures: 0,
        };
        this.ensure_worker();
        this
    }

    fn respawn_backoff(&self) -> std::time::Duration {
        match self.spawn_failures {
            0 | 1 => std::time::Duration::from_millis(500),
            2 => std::time::Duration::from_secs(1),
            3 => std::time::Duration::from_secs(2),
            _ => std::time::Duration::from_secs(5),
        }
    }

    fn xdotool_bin() -> PathBuf {
        for candidate in ["/usr/bin/xdotool", "/usr/local/bin/xdotool"] {
            let p = Path::new(candidate);
            if p.is_file() {
                return p.to_path_buf();
            }
        }
        find_in_path("xdotool").unwrap_or_else(|| PathBuf::from("/usr/bin/xdotool"))
    }

    fn desktop_size(&mut self) -> Option<[u32; 2]> {
        if self.desktop.is_none() {
            let out = Command::new(Self::xdotool_bin())
                .env("DISPLAY", &self.display)
                .arg("getdisplaygeometry")
                .output()
                .ok()?;
            if out.status.success() {
                let text = std::str::from_utf8(&out.stdout).ok()?;
                let (width, height) = text.trim().split_once(' ')?;
                let size = [width.parse().ok()?, height.parse().ok()?];
                self.desktop = size.iter().all(|&n| n > 0).then_some(size);
            }
        }
        self.desktop
    }

    fn ensure_worker(&mut self) {
        if self.stdin.is_some() {
            return;
        }
        if self
            .retry_at
            .is_some_and(|at| std::time::Instant::now() < at)
        {
            return;
        }
        match Command::new(Self::xdotool_bin())
            .env("DISPLAY", &self.display)
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(mut child) => {
                self.stdin = child.stdin.take();
                self.worker = Some(child);
                self.retry_at = None;
            }
            Err(_) => {
                self.spawn_failures = self.spawn_failures.saturating_add(1);
                self.retry_at = Some(std::time::Instant::now() + self.respawn_backoff());
            }
        }
    }

    fn send_cmd(&mut self, line: &str, fallback_args: &[&str]) {
        self.ensure_worker();
        let had_stdin = self.stdin.is_some();
        if let Some(stdin) = &mut self.stdin {
            if stdin
                .write_all(line.as_bytes())
                .and_then(|()| stdin.write_all(b"\n"))
                .and_then(|()| stdin.flush())
                .is_ok()
            {
                self.spawn_failures = 0;
                self.retry_at = None;
                return;
            }
        }
        if had_stdin {
            self.stdin = None;
            if let Some(mut old) = self.worker.take() {
                let _ = old.kill();
                let _ = old.wait();
            }
            self.spawn_failures = self.spawn_failures.saturating_add(1);
            self.retry_at = Some(std::time::Instant::now() + self.respawn_backoff());
            match Command::new(Self::xdotool_bin())
                .env("DISPLAY", &self.display)
                .args(fallback_args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
            {
                Ok(st) if !st.success() => {
                    eprintln!("[piulink-linux] xdotool fallback exited with {st}");
                }
                Err(err) => {
                    eprintln!("[piulink-linux] xdotool fallback failed: {err}");
                }
                Ok(_) => {}
            }
        }
    }
}

impl Drop for LinuxXdotoolInput {
    fn drop(&mut self) {
        self.stdin = None;
        if let Some(mut child) = self.worker.take() {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
            while matches!(child.try_wait(), Ok(None)) && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl InputSink for LinuxXdotoolInput {
    fn mouse_move_rel(&mut self, dx: i16, dy: i16) {
        let xs = dx.to_string();
        let ys = dy.to_string();
        self.send_cmd(
            &format!("mousemove_relative -- {xs} {ys}"),
            &["mousemove_relative", "--", &xs, &ys],
        );
    }

    fn mouse_move_abs(&mut self, x: i16, y: i16, ref_w: i16, ref_h: i16) {
        let Some(desktop) = self.desktop_size() else {
            return;
        };
        if ref_w <= 0 || ref_h <= 0 {
            return;
        }
        let [xs, ys] = map_x11_pointer(
            [x, y], [ref_w, ref_h], desktop, self.video, x11_region(),
        ).map(|v| v.to_string());
        self.send_cmd(&format!("mousemove {xs} {ys}"), &["mousemove", &xs, &ys]);
    }

    fn mouse_button(&mut self, down: bool, button: u8) {
        let xbtn = match button {
            1 => "1",
            2 => "2",
            3 => "3",
            4 => "8",
            5 => "9",
            _ => "1",
        };
        let action = if down { "mousedown" } else { "mouseup" };
        self.send_cmd(&format!("{action} {xbtn}"), &[action, xbtn]);
    }

    fn mouse_scroll(&mut self, clicks: i16) {
        if clicks == 0 {
            return;
        }
        let btn = if clicks > 0 { "4" } else { "5" };
        let count = clicks.unsigned_abs().to_string();
        self.send_cmd(
            &format!("click --repeat {count} --delay 0 {btn}"),
            &["click", "--repeat", &count, "--delay", "0", btn],
        );
    }

    fn mouse_scroll_horizontal(&mut self, clicks: i16) {
        if clicks == 0 {
            return;
        }
        let btn = if clicks > 0 { "7" } else { "6" };
        let count = clicks.clamp(-64, 64).unsigned_abs().to_string();
        self.send_cmd(
            &format!("click --repeat {count} --delay 0 {btn}"),
            &["click", "--repeat", &count, "--delay", "0", btn],
        );
    }

    fn input_text(&mut self, text: &str) -> bool {
        type_unicode(self, text)
    }

    fn key_event(&mut self, vk_code: u16, down: bool) {
        let action = if down { "keydown" } else { "keyup" };
        let Some(keysym) = super::linux_keysym::vk_to_x11_keysym(vk_code) else {
            return;
        };
        self.send_cmd(&format!("{action} {keysym}"), &[action, keysym]);
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn is_root_owned_not_writable(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return false;
    }
    meta.uid() == 0 && (meta.mode() & 0o022) == 0
}

fn resolve_trusted_system_ffmpeg() -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    for candidate in ["/usr/bin/ffmpeg", "/bin/ffmpeg"] {
        let Ok(canon) = fs::canonicalize(candidate) else {
            continue;
        };
        let Ok(meta) = fs::metadata(&canon) else {
            continue;
        };
        if !meta.is_file() || (meta.mode() & 0o111) == 0 {
            continue;
        }
        let mut all_trusted = true;
        let mut cur: Option<&Path> = Some(canon.as_path());
        while let Some(p) = cur {
            if !is_root_owned_not_writable(p) {
                all_trusted = false;
                break;
            }
            cur = p.parent();
        }
        if all_trusted {
            return Some(canon.to_string_lossy().into_owned());
        }
    }
    None
}

fn resolve_media_helper() -> String {
    if let Ok(explicit) = env::var("PIULINK_FFMPEG") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    if let Some(ffmpeg) = find_in_path("ffmpeg") {
        return ffmpeg.to_string_lossy().into_owned();
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("piulink-linux-host");
            if sibling.is_file() {
                return sibling.to_string_lossy().into_owned();
            }
        }
    }
    if let Some(host_bin) = find_in_path("piulink-linux-host") {
        return host_bin.to_string_lossy().into_owned();
    }
    "ffmpeg".into()
}

fn parse_drm_mode(line: &str) -> Option<(u32, u32)> {
    let trimmed = line.trim();
    let (w, rest) = trimmed.split_once('x')?;
    let h_part = rest
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or("");
    let width: u32 = w.parse().ok()?;
    let height: u32 = h_part.parse().ok()?;
    (width >= 320 && height >= 200).then_some((width, height))
}

fn enumerate_drm_displays() -> Vec<DisplayInfo> {
    let mut list = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        return list;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let status_path = path.join("status");
        let Ok(status) = fs::read_to_string(&status_path) else {
            continue;
        };
        if status.trim() != "connected" {
            continue;
        }
        let modes_path = path.join("modes");
        let (width, height) = fs::read_to_string(&modes_path)
            .ok()
            .and_then(|text| text.lines().find_map(parse_drm_mode))
            .unwrap_or((1920, 1080));
        let raw_name = entry.file_name().to_string_lossy().into_owned();
        let connector = raw_name
            .split_once('-')
            .map_or(raw_name.as_str(), |(_, rest)| rest)
            .to_owned();
        list.push(DisplayInfo {
            id: connector.clone(),
            name: connector,
            width,
            height,
            refresh_hz: 60,
        });
    }
    list
}

fn can_open_x11_display(display_name: &str) -> bool {
    let Some(lib) = libx11_test() else {
        return false;
    };
    let Ok(cstr) = CString::new(display_name) else {
        return false;
    };
    let dpy = unsafe { (lib.XOpenDisplay)(cstr.as_ptr()) };
    if dpy.is_null() {
        return false;
    }
    unsafe {
        (lib.XCloseDisplay)(dpy);
    }
    true
}

fn find_vaapi_render_device() -> Option<String> {
    if let Ok(explicit) = env::var("PIULINK_VAAPI_DEVICE") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() && Path::new(trimmed).exists() {
            return Some(trimmed.to_owned());
        }
    }
    if let Ok(entries) = std::fs::read_dir("/dev/dri") {
        let mut nodes: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.starts_with("renderD")
                    .then(|| e.path().to_string_lossy().into_owned())
            })
            .collect();
        nodes.sort();
        if let Some(first) = nodes.into_iter().next() {
            return Some(first);
        }
    }
    Path::new("/dev/dri/renderD128")
        .exists()
        .then(|| "/dev/dri/renderD128".to_string())
}

fn is_hw_ffmpeg_encoder(encoder: &str) -> bool {
    encoder.ends_with("_nvenc") || encoder.ends_with("_vaapi") || encoder.ends_with("_qsv")
}

fn software_fallback_encoder(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::H264 => "libx264",
        VideoCodec::Hevc => "libx265",
    }
}

fn read_bounded_stderr(stderr: Option<std::process::ChildStderr>, max_bytes: usize) -> String {
    let Some(mut pipe) = stderr else {
        return String::new();
    };
    let mut buf = Vec::with_capacity(max_bytes.min(512));
    let _ = pipe.by_ref().take(max_bytes as u64).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" | ")
}

fn probe_ffmpeg_hw_encoder(ffmpeg: &Path, encoder: &str, vaapi_dev: Option<&str>) -> bool {
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    if encoder.ends_with("_vaapi") {
        if let Some(dev) = vaapi_dev {
            cmd.args(["-vaapi_device", dev]);
        }
    }
    cmd.args([
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=256x256:d=0.05",
        "-frames:v",
        "1",
    ]);
    if encoder.ends_with("_vaapi") {
        cmd.args(["-vf", "format=nv12,hwupload"]);
    } else {
        cmd.args(["-pix_fmt", "yuv420p"]);
    }
    cmd.args(["-c:v", encoder, "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let Ok(mut child) = cmd.spawn() else {
        eprintln!(
            "[piulink-linux] hw encoder probe spawn failed: encoder={encoder} vaapi={:?}",
            vaapi_dev
        );
        return false;
    };
    let stderr_pipe = child.stderr.take();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return true;
                }
                let detail = read_bounded_stderr(stderr_pipe, 512);
                eprintln!(
                    "[piulink-linux] hw encoder probe failed: encoder={encoder} vaapi={:?} status={status} stderr={}",
                    vaapi_dev,
                    if detail.is_empty() { "<empty>" } else { &detail }
                );
                return false;
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let detail = read_bounded_stderr(stderr_pipe, 512);
                    eprintln!(
                        "[piulink-linux] hw encoder probe timed out (3s): encoder={encoder} vaapi={:?} stderr={}",
                        vaapi_dev,
                        if detail.is_empty() { "<empty>" } else { &detail }
                    );
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                eprintln!(
                    "[piulink-linux] hw encoder probe wait error: encoder={encoder} vaapi={:?} err={err}",
                    vaapi_dev
                );
                return false;
            }
        }
    }
}

fn validate_explicit_encoder(encoder: &str, codec: VideoCodec) -> Result<()> {
    let lower = encoder.to_ascii_lowercase();
    let looks_hevc = lower.contains("hevc") || lower.contains("265");
    let looks_h264 = lower.contains("h264") || lower.contains("264") || lower.contains("avc");
    match codec {
        VideoCodec::H264 if looks_hevc && !looks_h264 => {
            anyhow::bail!(
                "explicit PIULINK_ENCODER '{encoder}' is HEVC-only and incompatible with negotiated H.264 stream"
            );
        }
        VideoCodec::Hevc if looks_h264 && !looks_hevc => {
            anyhow::bail!(
                "explicit PIULINK_ENCODER '{encoder}' is H.264-only and incompatible with negotiated HEVC stream"
            );
        }
        _ => Ok(()),
    }
}

const HW_PROBE_FAILURE_TTL: std::time::Duration = std::time::Duration::from_secs(60);

fn select_hw_encoder_with_probe<F>(
    codec: VideoCodec,
    encoders_output: &str,
    has_nvidia: bool,
    vaapi_dev: Option<&str>,
    mut probe: F,
) -> String
where
    F: FnMut(&str, Option<&str>) -> bool,
{
    let has_vaapi = vaapi_dev.is_some();
    let (candidates, fallback) = match codec {
        VideoCodec::H264 => (["h264_nvenc", "h264_vaapi", "h264_qsv"], "libx264"),
        VideoCodec::Hevc => (["hevc_nvenc", "hevc_vaapi", "hevc_qsv"], "libx265"),
    };
    for cand in candidates {
        let dev_ok = if cand.ends_with("_nvenc") {
            has_nvidia
        } else {
            has_vaapi
        };
        if dev_ok && encoders_output.contains(&format!(" {cand} ")) && probe(cand, vaapi_dev) {
            return cand.into();
        }
    }
    fallback.into()
}

fn resolve_ffmpeg_encoder_choice<F>(
    preferred_enc: &str,
    codec: VideoCodec,
    auto_detect: F,
) -> Result<(String, &'static str)>
where
    F: FnOnce(VideoCodec) -> String,
{
    let trimmed = preferred_enc.trim();
    let muxer = match codec {
        VideoCodec::Hevc => "hevc",
        VideoCodec::H264 => "h264",
    };
    let enc = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        auto_detect(codec)
    } else if trimmed.eq_ignore_ascii_case("software") || trimmed.eq_ignore_ascii_case("cpu") {
        match codec {
            VideoCodec::H264 => "libx264".to_string(),
            VideoCodec::Hevc => "libx265".to_string(),
        }
    } else {
        validate_explicit_encoder(trimmed, codec)?;
        trimmed.to_string()
    };
    Ok((enc, muxer))
}

fn build_ffmpeg_encoder_args(
    encoder: &str,
    codec: VideoCodec,
    bitrate_kbps: u32,
    fps: u32,
) -> Vec<String> {
    let gop = (fps.max(1) * 2).max(60);
    let mut args = vec![
        "-c:v".to_string(),
        encoder.to_string(),
        "-b:v".to_string(),
        format!("{}k", bitrate_kbps.max(500)),
        "-maxrate".to_string(),
        format!("{}k", bitrate_kbps.max(500)),
        "-bufsize".to_string(),
        format!("{}k", (bitrate_kbps / 2).max(250)),
        "-g".to_string(),
        gop.to_string(),
    ];
    if encoder.ends_with("_nvenc") {
        args.extend(
            [
                "-preset",
                "p2",
                "-tune",
                "ull",
                "-bf",
                "0",
                "-delay",
                "0",
                "-zerolatency",
                "1",
                "-rc",
                "cbr",
                "-multipass",
                "qres",
                "-refs",
                "1",
            ]
            .into_iter()
            .map(String::from),
        );
    } else if encoder.ends_with("_vaapi") {
        // Use VBR (bounded by -b:v/-maxrate/-bufsize) to avoid CBR filler-data NAL bloat
        // and native `-aud 1` instead of `h264_metadata=aud=insert` (which fails on VAAPI
        // filler NAL unit type 12 in FFmpeg 8+ and drops all subsequent frames).
        args.extend(["-bf", "0", "-rc_mode", "VBR", "-aud", "1"].into_iter().map(String::from));
    } else if encoder.ends_with("_qsv") {
        args.extend(
            [
                "-preset",
                "medium",
                "-async_depth",
                "1",
                "-forced_idr",
                "1",
                "-low_delay_brc",
                "1",
                "-bf",
                "0",
            ]
            .into_iter()
            .map(String::from),
        );
    } else if encoder == "libx264" {
        args.extend(
            [
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
                "-slices",
                "4",
                "-rc-lookahead",
                "0",
                "-x264-params",
                "repeat-headers=1:scenecut=0:sync-lookahead=0",
            ]
            .into_iter()
            .map(String::from),
        );
    } else if encoder == "libx265" {
        args.extend(
            [
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
                "-x265-params",
                "info=0:repeat-headers=1:scenecut=0:open-gop=0",
            ]
            .into_iter()
            .map(String::from),
        );
    }
    if !encoder.ends_with("_vaapi") {
        let delimiter = match codec {
            VideoCodec::H264 => "h264_metadata=aud=insert",
            VideoCodec::Hevc => "hevc_metadata=aud=insert",
        };
        args.push("-bsf:v".to_string());
        args.push(delimiter.to_string());
    }
    args
}

fn detect_ffmpeg_hw_encoder(ffmpeg: &Path, codec: VideoCodec) -> String {
    use std::sync::Mutex;
    struct CachedEncoders {
        ffmpeg_path: PathBuf,
        h264: String,
        hevc: String,
        vaapi: Option<String>,
        nvidia: bool,
        probed_at: std::time::Instant,
    }
    static DETECTED: Mutex<Option<CachedEncoders>> = Mutex::new(None);
    let canonical_ffmpeg = fs::canonicalize(ffmpeg).unwrap_or_else(|_| ffmpeg.to_path_buf());
    let current_vaapi = find_vaapi_render_device();
    let has_nvidia = Path::new("/dev/nvidia0").exists();
    let has_hw_device = has_nvidia || current_vaapi.is_some();
    if let Ok(guard) = DETECTED.lock() {
        if let Some(cached) = guard.as_ref() {
            let requested_sw = match codec {
                VideoCodec::H264 => cached.h264 == "libx264",
                VideoCodec::Hevc => cached.hevc == "libx265",
            };
            let expired =
                has_hw_device && requested_sw && cached.probed_at.elapsed() >= HW_PROBE_FAILURE_TTL;
            if !expired
                && cached.ffmpeg_path == canonical_ffmpeg
                && cached.vaapi == current_vaapi
                && cached.nvidia == has_nvidia
            {
                return match codec {
                    VideoCodec::H264 => cached.h264.clone(),
                    VideoCodec::Hevc => cached.hevc.clone(),
                };
            }
        }
    }
    let output = match Command::new(ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
        _ => {
            return match codec {
                VideoCodec::H264 => "libx264".to_string(),
                VideoCodec::Hevc => "libx265".to_string(),
            };
        }
    };
    let vaapi_ref = current_vaapi.as_deref();
    let h264 = select_hw_encoder_with_probe(
        VideoCodec::H264,
        &output,
        has_nvidia,
        vaapi_ref,
        |cand, dev| probe_ffmpeg_hw_encoder(ffmpeg, cand, dev),
    );
    let hevc = select_hw_encoder_with_probe(
        VideoCodec::Hevc,
        &output,
        has_nvidia,
        vaapi_ref,
        |cand, dev| probe_ffmpeg_hw_encoder(ffmpeg, cand, dev),
    );
    eprintln!(
        "[piulink-linux] auto-selected ffmpeg encoders (verified): h264={h264}, hevc={hevc}, nvidia={has_nvidia}, vaapi={:?}",
        current_vaapi
    );
    if let Ok(mut guard) = DETECTED.lock() {
        *guard = Some(CachedEncoders {
            ffmpeg_path: canonical_ffmpeg,
            h264: h264.clone(),
            hevc: hevc.clone(),
            vaapi: current_vaapi,
            nvidia: has_nvidia,
            probed_at: std::time::Instant::now(),
        });
    }
    match codec {
        VideoCodec::H264 => h264,
        VideoCodec::Hevc => hevc,
    }
}

const GRAPHICAL_ENV_KEYS: &[&str] = &[
    "WAYLAND_DISPLAY",
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
    "DISPLAY",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
    "NIRI_SOCKET",
];

fn parse_systemd_environment_lines(raw: &str) -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    for line in raw.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if !GRAPHICAL_ENV_KEYS.contains(&key) {
            continue;
        }
        let mut val = v.trim();
        if val.len() >= 2
            && ((val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\'')))
        {
            val = &val[1..val.len() - 1];
        }
        if !val.is_empty() && !val.contains('\0') {
            map.insert(key.to_string(), val.to_string());
        }
    }
    map
}

fn discover_wayland_socket_in_dir(runtime_dir: &Path) -> Option<String> {
    let preferred = runtime_dir.join("wayland-0");
    if preferred.exists() {
        return Some("wayland-0".to_string());
    }
    let entries = fs::read_dir(runtime_dir).ok()?;
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (name.starts_with("wayland-") && !name.ends_with(".lock")).then_some(name)
        })
        .collect();
    names.sort();
    names.into_iter().next()
}

fn discover_xauthority_in_dir(runtime_dir: &Path) -> Option<String> {
    if let Ok(entries) = fs::read_dir(runtime_dir) {
        let mut candidates: Vec<(Option<std::time::SystemTime>, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with(".mutter-Xwaylandauth.") || name.starts_with("xauth_") {
                    let p = e.path();
                    let mtime = fs::metadata(&p).ok().and_then(|m| m.modified().ok());
                    Some((mtime, p))
                } else {
                    None
                }
            })
            .collect();
        candidates.sort_by(|a, b| b.0.cmp(&a.0));
        if let Some((_, best)) = candidates.into_iter().next() {
            return Some(best.to_string_lossy().into_owned());
        }
    }
    let gdm_auth = runtime_dir.join("gdm/Xauthority");
    if gdm_auth.is_file() {
        return Some(gdm_auth.to_string_lossy().into_owned());
    }
    if let Ok(home) = env::var("HOME") {
        let home_auth = PathBuf::from(home).join(".Xauthority");
        if home_auth.is_file() {
            return Some(home_auth.to_string_lossy().into_owned());
        }
    }
    None
}

fn probe_live_graphical_env() -> std::collections::BTreeMap<String, String> {
    static CACHE: OnceLock<Mutex<(Option<Instant>, std::collections::BTreeMap<String, String>)>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new((None, std::collections::BTreeMap::new())));
    if let Ok(guard) = cache.lock() {
        if let Some(ts) = guard.0 {
            if ts.elapsed() < Duration::from_secs(2) {
                return guard.1.clone();
            }
        }
    }

    let mut map = std::collections::BTreeMap::new();
    for &key in GRAPHICAL_ENV_KEYS {
        if let Ok(val) = env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                map.insert(key.to_string(), trimmed.to_string());
            }
        }
    }

    let uid = unsafe { libc::getuid() };
    let default_runtime_dir = PathBuf::from(format!("/run/user/{uid}"));
    if !map.contains_key("XDG_RUNTIME_DIR") && default_runtime_dir.is_dir() {
        map.insert(
            "XDG_RUNTIME_DIR".to_string(),
            default_runtime_dir.to_string_lossy().into_owned(),
        );
    }
    let runtime_dir = map
        .get("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or(default_runtime_dir);
    if !map.contains_key("DBUS_SESSION_BUS_ADDRESS") {
        let bus = runtime_dir.join("bus");
        if bus.exists() {
            map.insert(
                "DBUS_SESSION_BUS_ADDRESS".to_string(),
                format!("unix:path={}", bus.display()),
            );
        }
    }

    let needs_probe = !map.contains_key("WAYLAND_DISPLAY")
        || !map.contains_key("XDG_CURRENT_DESKTOP")
        || !map.contains_key("DISPLAY")
        || !map.contains_key("XAUTHORITY");
    if needs_probe {
        let mut sys_cmd = Command::new("systemctl");
        sys_cmd
            .args(["--user", "show-environment"])
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        if let Some(rt) = map.get("XDG_RUNTIME_DIR") {
            sys_cmd.env("XDG_RUNTIME_DIR", rt);
        }
        if let Some(bus) = map.get("DBUS_SESSION_BUS_ADDRESS") {
            sys_cmd.env("DBUS_SESSION_BUS_ADDRESS", bus);
        }
        if let Ok(out) = sys_cmd.output() {
            if out.status.success() {
                for (k, v) in parse_systemd_environment_lines(&String::from_utf8_lossy(&out.stdout))
                {
                    map.entry(k).or_insert(v);
                }
            }
        }
    }

    if !map.contains_key("WAYLAND_DISPLAY") && runtime_dir.is_dir() {
        if let Some(sock) = discover_wayland_socket_in_dir(&runtime_dir) {
            map.insert("WAYLAND_DISPLAY".to_string(), sock);
        }
    }
    if map.contains_key("WAYLAND_DISPLAY") && !map.contains_key("XDG_SESSION_TYPE") {
        map.insert("XDG_SESSION_TYPE".to_string(), "wayland".to_string());
    }
    if !map.contains_key("XAUTHORITY") && runtime_dir.is_dir() {
        if let Some(xauth) = discover_xauthority_in_dir(&runtime_dir) {
            map.insert("XAUTHORITY".to_string(), xauth);
        }
    }
    if !map.contains_key("DISPLAY") && Path::new("/tmp/.X11-unix/X0").exists() {
        map.insert("DISPLAY".to_string(), ":0".to_string());
    }

    if !map.contains_key("XDG_CURRENT_DESKTOP") || !map.contains_key("XDG_SESSION_TYPE") {
        if let Ok(user) = env::var("USER") {
            if !user.trim().is_empty() {
                if let Ok(out) = Command::new("loginctl")
                    .args(["show-user", user.trim(), "-p", "Display", "--value"])
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                {
                    let sid = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if out.status.success() && !sid.is_empty() {
                        if let Ok(sout) = Command::new("loginctl")
                            .args(["show-session", &sid, "-p", "Type", "-p", "Desktop"])
                            .stdin(Stdio::null())
                            .stderr(Stdio::null())
                            .output()
                        {
                            if sout.status.success() {
                                for line in String::from_utf8_lossy(&sout.stdout).lines() {
                                    if let Some(t) = line.strip_prefix("Type=") {
                                        let t = t.trim();
                                        if matches!(t, "wayland" | "x11") {
                                            map.entry("XDG_SESSION_TYPE".to_string())
                                                .or_insert_with(|| t.to_string());
                                        }
                                    } else if let Some(d) = line.strip_prefix("Desktop=") {
                                        let d = d.trim();
                                        if !d.is_empty() {
                                            map.entry("XDG_CURRENT_DESKTOP".to_string())
                                                .or_insert_with(|| d.to_string());
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if let Ok(mut guard) = cache.lock() {
        *guard = (Some(Instant::now()), map.clone());
    }
    map
}

/// Populates any missing graphical session environment variables in the current process
/// (guarded by a mutex so concurrent calls are serialized) and returns the merged map.
fn sync_graphical_env() -> std::collections::BTreeMap<String, String> {
    static ENV_WRITE_LOCK: Mutex<()> = Mutex::new(());
    let map = probe_live_graphical_env();
    if let Ok(_guard) = ENV_WRITE_LOCK.lock() {
        for (k, v) in &map {
            let missing = env::var(k).map(|cur| cur.trim().is_empty()).unwrap_or(true);
            if missing {
                env::set_var(k, v);
            }
        }
    }
    map
}

fn is_wayland_session() -> bool {
    if env::var("XDG_SESSION_TYPE")
        .map(|v| v.trim().eq_ignore_ascii_case("wayland"))
        .unwrap_or(false)
    {
        return true;
    }
    if env::var("WAYLAND_DISPLAY")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
    {
        return true;
    }
    let live = sync_graphical_env();
    live.get("XDG_SESSION_TYPE")
        .is_some_and(|v| v.eq_ignore_ascii_case("wayland"))
        || live.get("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

fn piulink_linux_state_dir() -> Option<PathBuf> {
    if let Ok(xdg) = env::var("XDG_DATA_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join("piulink-linux").join("state"));
        }
    }
    let home = env::var("HOME").ok()?;
    let trimmed = home.trim();
    (!trimmed.is_empty())
        .then(|| PathBuf::from(trimmed).join(".local/share/piulink-linux/state"))
}

fn portal_restore_token_path() -> Option<PathBuf> {
    piulink_linux_state_dir().map(|dir| dir.join("wayland-portal-restore-token"))
}

fn load_portal_restore_token() -> Option<String> {
    let path = portal_restore_token_path()?;
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim().to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn save_portal_restore_token(token: &str) {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return;
    }
    let Some(path) = portal_restore_token_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("tmp");
    if let Ok(mut f) = fs::File::create(&tmp) {
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        if f.write_all(trimmed.as_bytes()).is_ok() && f.sync_all().is_ok() {
            let _ = fs::rename(&tmp, &path);
        } else {
            let _ = fs::remove_file(&tmp);
        }
    }
}

fn vk_to_evdev_keycode(vk_code: u16) -> Option<i32> {
    let code = match vk_code {
        0x08 => 14,  // KEY_BACKSPACE
        0x09 => 15,  // KEY_TAB
        0x0D => 28,  // KEY_ENTER
        0x10 | 0xA0 => 42, // KEY_LEFTSHIFT
        0xA1 => 54,  // KEY_RIGHTSHIFT
        0x11 | 0xA2 => 29, // KEY_LEFTCTRL
        0xA3 => 97,  // KEY_RIGHTCTRL
        0x12 | 0xA4 => 56, // KEY_LEFTALT
        0xA5 => 100, // KEY_RIGHTALT
        0x13 => 119, // KEY_PAUSE
        0x14 => 58,  // KEY_CAPSLOCK
        0x1B => 1,   // KEY_ESC
        0x20 => 57,  // KEY_SPACE
        0x21 => 104, // KEY_PAGEUP
        0x22 => 109, // KEY_PAGEDOWN
        0x23 => 107, // KEY_END
        0x24 => 102, // KEY_HOME
        0x25 => 105, // KEY_LEFT
        0x26 => 103, // KEY_UP
        0x27 => 106, // KEY_RIGHT
        0x28 => 108, // KEY_DOWN
        0x2C => 99,  // KEY_SYSRQ
        0x2D => 110, // KEY_INSERT
        0x2E => 111, // KEY_DELETE
        0x30 => 11,  // KEY_0
        0x31 => 2,   // KEY_1
        0x32 => 3,   // KEY_2
        0x33 => 4,   // KEY_3
        0x34 => 5,   // KEY_4
        0x35 => 6,   // KEY_5
        0x36 => 7,   // KEY_6
        0x37 => 8,   // KEY_7
        0x38 => 9,   // KEY_8
        0x39 => 10,  // KEY_9
        0x41 => 30,  // KEY_A
        0x42 => 48,  // KEY_B
        0x43 => 46,  // KEY_C
        0x44 => 32,  // KEY_D
        0x45 => 18,  // KEY_E
        0x46 => 33,  // KEY_F
        0x47 => 34,  // KEY_G
        0x48 => 35,  // KEY_H
        0x49 => 23,  // KEY_I
        0x4A => 36,  // KEY_J
        0x4B => 37,  // KEY_K
        0x4C => 38,  // KEY_L
        0x4D => 50,  // KEY_M
        0x4E => 49,  // KEY_N
        0x4F => 24,  // KEY_O
        0x50 => 25,  // KEY_P
        0x51 => 16,  // KEY_Q
        0x52 => 19,  // KEY_R
        0x53 => 31,  // KEY_S
        0x54 => 20,  // KEY_T
        0x55 => 22,  // KEY_U
        0x56 => 47,  // KEY_V
        0x57 => 17,  // KEY_W
        0x58 => 45,  // KEY_X
        0x59 => 21,  // KEY_Y
        0x5A => 44,  // KEY_Z
        0x5B => 125, // KEY_LEFTMETA
        0x5C => 126, // KEY_RIGHTMETA
        0x60 => 82,  // KEY_KP0
        0x61 => 79,  // KEY_KP1
        0x62 => 80,  // KEY_KP2
        0x63 => 81,  // KEY_KP3
        0x64 => 75,  // KEY_KP4
        0x65 => 76,  // KEY_KP5
        0x66 => 77,  // KEY_KP6
        0x67 => 71,  // KEY_KP7
        0x68 => 72,  // KEY_KP8
        0x69 => 73,  // KEY_KP9
        0x6A => 55,  // KEY_KPASTERISK
        0x6B => 78,  // KEY_KPPLUS
        0x6D => 74,  // KEY_KPMINUS
        0x6E => 83,  // KEY_KPDOT
        0x6F => 98,  // KEY_KPSLASH
        0x70 => 59,  // KEY_F1
        0x71 => 60,  // KEY_F2
        0x72 => 61,  // KEY_F3
        0x73 => 62,  // KEY_F4
        0x74 => 63,  // KEY_F5
        0x75 => 64,  // KEY_F6
        0x76 => 65,  // KEY_F7
        0x77 => 66,  // KEY_F8
        0x78 => 67,  // KEY_F9
        0x79 => 68,  // KEY_F10
        0x7A => 87,  // KEY_F11
        0x7B => 88,  // KEY_F12
        0x90 => 69,  // KEY_NUMLOCK
        0x91 => 70,  // KEY_SCROLLLOCK
        0xBA => 39,  // KEY_SEMICOLON
        0xBB => 13,  // KEY_EQUAL
        0xBC => 51,  // KEY_COMMA
        0xBD => 12,  // KEY_MINUS
        0xBE => 52,  // KEY_DOT
        0xBF => 53,  // KEY_SLASH
        0xC0 => 41,  // KEY_GRAVE
        0xDB => 26,  // KEY_LEFTBRACE
        0xDC => 43,  // KEY_BACKSLASH
        0xDD => 27,  // KEY_RIGHTBRACE
        0xDE => 40,  // KEY_APOSTROPHE
        _ => return None,
    };
    Some(code)
}

fn button_to_evdev(button: u8) -> i32 {
    match button {
        1 => 0x110, // BTN_LEFT
        2 => 0x112, // BTN_MIDDLE
        3 => 0x111, // BTN_RIGHT
        4 => 0x113, // BTN_SIDE
        5 => 0x114, // BTN_EXTRA
        _ => 0x110,
    }
}

#[allow(non_snake_case)]
struct LibSdBus {
    sd_bus_open_user: unsafe extern "C" fn(*mut *mut c_void) -> c_int,
    sd_bus_flush_close_unref: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    sd_bus_set_method_call_timeout: unsafe extern "C" fn(*mut c_void, u64) -> c_int,
    sd_bus_get_unique_name: unsafe extern "C" fn(*mut c_void, *mut *const c_char) -> c_int,
    sd_bus_add_match: unsafe extern "C" fn(
        *mut c_void,
        *mut *mut c_void,
        *const c_char,
        *const c_void,
        *mut c_void,
    ) -> c_int,
    sd_bus_slot_unref: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    sd_bus_message_new_method_call: unsafe extern "C" fn(
        *mut c_void,
        *mut *mut c_void,
        *const c_char,
        *const c_char,
        *const c_char,
        *const c_char,
    ) -> c_int,
    sd_bus_message_open_container:
        unsafe extern "C" fn(*mut c_void, c_char, *const c_char) -> c_int,
    sd_bus_message_close_container: unsafe extern "C" fn(*mut c_void) -> c_int,
    sd_bus_message_append_basic:
        unsafe extern "C" fn(*mut c_void, c_char, *const c_void) -> c_int,
    sd_bus_message_enter_container:
        unsafe extern "C" fn(*mut c_void, c_char, *const c_char) -> c_int,
    sd_bus_message_exit_container: unsafe extern "C" fn(*mut c_void) -> c_int,
    sd_bus_message_read_basic: unsafe extern "C" fn(*mut c_void, c_char, *mut c_void) -> c_int,
    sd_bus_message_peek_type:
        unsafe extern "C" fn(*mut c_void, *mut c_char, *mut *const c_char) -> c_int,
    sd_bus_message_skip: unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int,
    sd_bus_message_unref: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    sd_bus_call: unsafe extern "C" fn(
        *mut c_void,
        *mut c_void,
        u64,
        *mut c_void,
        *mut *mut c_void,
    ) -> c_int,
    sd_bus_process: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int,
    sd_bus_wait: unsafe extern "C" fn(*mut c_void, u64) -> c_int,
    sd_bus_message_is_signal:
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
    sd_bus_message_get_path: unsafe extern "C" fn(*mut c_void) -> *const c_char,
}

unsafe impl Send for LibSdBus {}
unsafe impl Sync for LibSdBus {}

fn libsdbus() -> Option<&'static LibSdBus> {
    static LIB: OnceLock<Option<LibSdBus>> = OnceLock::new();
    LIB.get_or_init(|| unsafe {
        let raw = dlopen(c"libsystemd.so.0".as_ptr(), RTLD_LAZY | RTLD_LOCAL);
        if raw.is_null() {
            return None;
        }
        macro_rules! sym {
            ($name:literal) => {{
                let p = dlsym(raw, $name.as_ptr());
                if p.is_null() {
                    let _ = dlclose(raw);
                    return None;
                }
                transmute(p)
            }};
        }
        Some(LibSdBus {
            sd_bus_open_user: sym!(c"sd_bus_open_user"),
            sd_bus_flush_close_unref: sym!(c"sd_bus_flush_close_unref"),
            sd_bus_set_method_call_timeout: sym!(c"sd_bus_set_method_call_timeout"),
            sd_bus_get_unique_name: sym!(c"sd_bus_get_unique_name"),
            sd_bus_add_match: sym!(c"sd_bus_add_match"),
            sd_bus_slot_unref: sym!(c"sd_bus_slot_unref"),
            sd_bus_message_new_method_call: sym!(c"sd_bus_message_new_method_call"),
            sd_bus_message_open_container: sym!(c"sd_bus_message_open_container"),
            sd_bus_message_close_container: sym!(c"sd_bus_message_close_container"),
            sd_bus_message_append_basic: sym!(c"sd_bus_message_append_basic"),
            sd_bus_message_enter_container: sym!(c"sd_bus_message_enter_container"),
            sd_bus_message_exit_container: sym!(c"sd_bus_message_exit_container"),
            sd_bus_message_read_basic: sym!(c"sd_bus_message_read_basic"),
            sd_bus_message_peek_type: sym!(c"sd_bus_message_peek_type"),
            sd_bus_message_skip: sym!(c"sd_bus_message_skip"),
            sd_bus_message_unref: sym!(c"sd_bus_message_unref"),
            sd_bus_call: sym!(c"sd_bus_call"),
            sd_bus_process: sym!(c"sd_bus_process"),
            sd_bus_wait: sym!(c"sd_bus_wait"),
            sd_bus_message_is_signal: sym!(c"sd_bus_message_is_signal"),
            sd_bus_message_get_path: sym!(c"sd_bus_message_get_path"),
        })
    })
    .as_ref()
}

struct PortalBus {
    raw: *mut c_void,
    lib: &'static LibSdBus,
}

unsafe impl Send for PortalBus {}

impl Drop for PortalBus {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                (self.lib.sd_bus_flush_close_unref)(self.raw);
            }
            self.raw = null_mut();
        }
    }
}

struct PortalMsg {
    raw: *mut c_void,
    lib: &'static LibSdBus,
}

impl Drop for PortalMsg {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                (self.lib.sd_bus_message_unref)(self.raw);
            }
            self.raw = null_mut();
        }
    }
}

struct PortalSlot {
    raw: *mut c_void,
    lib: &'static LibSdBus,
}

impl Drop for PortalSlot {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                (self.lib.sd_bus_slot_unref)(self.raw);
            }
            self.raw = null_mut();
        }
    }
}

const PORTAL_DEST: &CStr = c"org.freedesktop.portal.Desktop";
const PORTAL_PATH: &CStr = c"/org/freedesktop/portal/desktop";
const PORTAL_RD_IFACE: &CStr = c"org.freedesktop.portal.RemoteDesktop";
const PORTAL_SC_IFACE: &CStr = c"org.freedesktop.portal.ScreenCast";
const PORTAL_REQ_IFACE: &CStr = c"org.freedesktop.portal.Request";
const PORTAL_CALL_TIMEOUT_USEC: u64 = 5_000_000;

static PORTAL_TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_portal_token(prefix: &str) -> String {
    let seq = PORTAL_TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("piulink_{prefix}_{}_{}", std::process::id(), seq)
}

#[derive(Debug)]
enum PortalBlockReason {
    ScreenLocked(String),
    UserCancelled,
    Inhibited,
    ApprovalTimeout,
    Unavailable(String),
}

impl PortalBlockReason {
    fn chinese_log(&self) -> String {
        match self {
            Self::ScreenLocked(detail) => format!(
                "Wayland 录屏受阻：{detail}。正在输出诊断提示画面，请先解锁主机桌面或使用自动解锁功能后重连"
            ),
            Self::UserCancelled => {
                "Wayland 录屏受阻：主机用户取消了屏幕共享授权对话框，正在输出诊断提示画面".into()
            }
            Self::Inhibited => {
                "Wayland 录屏受阻：桌面环境抑制了会话创建（常见于锁屏或 gdm-greeter 界面），请先解锁主机后重试".into()
            }
            Self::ApprovalTimeout => {
                "Wayland 录屏受阻：等待主机确认 Wayland 屏幕共享授权超时（首次连接需在主机桌面点击允许，后续将自动复用持久令牌）".into()
            }
            Self::Unavailable(msg) => {
                format!("Wayland 录屏门户不可用（{msg}），正在输出诊断提示画面")
            }
        }
    }

    fn slate_zh(&self) -> (&'static str, &'static str) {
        match self {
            Self::ScreenLocked(_) => (
                "Linux 桌面已锁定",
                "请在 PiuLink 点击「串流控制 → 解锁屏幕」输入密码解锁，或在电脑前解锁",
            ),
            Self::UserCancelled => (
                "Linux 屏幕共享已取消",
                "请重新发起连接，并在 Linux 弹窗中点击「允许」",
            ),
            Self::Inhibited => (
                "Linux 桌面暂不可录屏",
                "当前处于锁屏或登录界面，请在 PiuLink 解锁或在电脑前解锁后重试",
            ),
            Self::ApprovalTimeout => (
                "等待 Linux 屏幕共享授权",
                "请在 Linux 电脑弹窗中点击「允许」，勾选记住后无需重复授权",
            ),
            Self::Unavailable(_) => (
                "Wayland 录屏门户不可用",
                "请检查 xdg-desktop-portal 与 PipeWire 服务状态",
            ),
        }
    }

    fn slate_en(&self) -> (&'static str, &'static str) {
        match self {
            Self::ScreenLocked(_) => (
                "PiuLink Linux Wayland",
                "Desktop Locked - Unlock in PiuLink or on the host",
            ),
            Self::UserCancelled => (
                "PiuLink Linux Wayland",
                "Wayland ScreenCast cancelled on host",
            ),
            Self::Inhibited => (
                "PiuLink Linux Wayland",
                "Wayland session inhibited (locked / gdm-greeter) - Unlock in PiuLink",
            ),
            Self::ApprovalTimeout => (
                "PiuLink Linux Wayland",
                "Waiting for Wayland ScreenCast approval on host",
            ),
            Self::Unavailable(_) => (
                "PiuLink Linux Wayland",
                "Wayland ScreenCast portal unavailable",
            ),
        }
    }
}

enum PortalVariant<'a> {
    Str(&'a str),
    U32(u32),
    Bool(bool),
}

fn append_portal_options(
    lib: &'static LibSdBus,
    msg: *mut c_void,
    entries: &[(&str, PortalVariant<'_>)],
) -> Result<()> {
    unsafe {
        if (lib.sd_bus_message_open_container)(msg, b'a' as c_char, c"{sv}".as_ptr()) < 0 {
            anyhow::bail!("sd_bus_message_open_container a{{sv}} failed");
        }
        for (k, v) in entries {
            let kc = CString::new(*k)?;
            if (lib.sd_bus_message_open_container)(msg, b'e' as c_char, c"sv".as_ptr()) < 0 {
                anyhow::bail!("sd_bus_message_open_container dict entry failed");
            }
            if (lib.sd_bus_message_append_basic)(msg, b's' as c_char, kc.as_ptr().cast()) < 0 {
                anyhow::bail!("sd_bus_message_append_basic dict key failed");
            }
            match v {
                PortalVariant::Str(s) => {
                    let sc = CString::new(*s)?;
                    if (lib.sd_bus_message_open_container)(msg, b'v' as c_char, c"s".as_ptr()) < 0
                        || (lib.sd_bus_message_append_basic)(
                            msg,
                            b's' as c_char,
                            sc.as_ptr().cast(),
                        ) < 0
                        || (lib.sd_bus_message_close_container)(msg) < 0
                    {
                        anyhow::bail!("append variant string failed");
                    }
                }
                PortalVariant::U32(n) => {
                    let val = *n;
                    if (lib.sd_bus_message_open_container)(msg, b'v' as c_char, c"u".as_ptr()) < 0
                        || (lib.sd_bus_message_append_basic)(
                            msg,
                            b'u' as c_char,
                            (&raw const val).cast(),
                        ) < 0
                        || (lib.sd_bus_message_close_container)(msg) < 0
                    {
                        anyhow::bail!("append variant u32 failed");
                    }
                }
                PortalVariant::Bool(b) => {
                    let val: c_int = if *b { 1 } else { 0 };
                    if (lib.sd_bus_message_open_container)(msg, b'v' as c_char, c"b".as_ptr()) < 0
                        || (lib.sd_bus_message_append_basic)(
                            msg,
                            b'b' as c_char,
                            (&raw const val).cast(),
                        ) < 0
                        || (lib.sd_bus_message_close_container)(msg) < 0
                    {
                        anyhow::bail!("append variant bool failed");
                    }
                }
            }
            if (lib.sd_bus_message_close_container)(msg) < 0 {
                anyhow::bail!("close dict entry failed");
            }
        }
        if (lib.sd_bus_message_close_container)(msg) < 0 {
            anyhow::bail!("close a{{sv}} failed");
        }
    }
    Ok(())
}

#[derive(Default, Debug)]
struct PortalResponseData {
    code: u32,
    session_handle: Option<String>,
    restore_token: Option<String>,
    stream_node_id: Option<u32>,
    stream_size: Option<[u32; 2]>,
    devices: Option<u32>,
}

fn parse_portal_response(lib: &'static LibSdBus, msg: *mut c_void) -> Result<PortalResponseData> {
    let mut data = PortalResponseData::default();
    unsafe {
        let mut code: u32 = 2;
        if (lib.sd_bus_message_read_basic)(msg, b'u' as c_char, (&raw mut code).cast()) <= 0 {
            anyhow::bail!("failed to read portal response code");
        }
        data.code = code;
        if (lib.sd_bus_message_enter_container)(msg, b'a' as c_char, c"{sv}".as_ptr()) <= 0 {
            return Ok(data);
        }
        while (lib.sd_bus_message_enter_container)(msg, b'e' as c_char, c"sv".as_ptr()) > 0 {
            let mut key_ptr: *const c_char = null();
            if (lib.sd_bus_message_read_basic)(msg, b's' as c_char, (&raw mut key_ptr).cast()) <= 0
                || key_ptr.is_null()
            {
                let _ = (lib.sd_bus_message_exit_container)(msg);
                break;
            }
            let key = CStr::from_ptr(key_ptr).to_string_lossy().into_owned();
            let mut vtype: c_char = 0;
            let mut vcontents: *const c_char = null();
            if (lib.sd_bus_message_peek_type)(msg, &mut vtype, &mut vcontents) <= 0
                || vcontents.is_null()
            {
                let _ = (lib.sd_bus_message_skip)(msg, c"v".as_ptr());
                let _ = (lib.sd_bus_message_exit_container)(msg);
                continue;
            }
            let sig = CStr::from_ptr(vcontents).to_string_lossy().into_owned();
            match (key.as_str(), sig.as_str()) {
                ("session_handle", "s") | ("restore_token", "s") => {
                    if (lib.sd_bus_message_enter_container)(msg, b'v' as c_char, c"s".as_ptr()) > 0 {
                        let mut val_ptr: *const c_char = null();
                        if (lib.sd_bus_message_read_basic)(
                            msg,
                            b's' as c_char,
                            (&raw mut val_ptr).cast(),
                        ) > 0
                            && !val_ptr.is_null()
                        {
                            let val = CStr::from_ptr(val_ptr).to_string_lossy().into_owned();
                            if key == "session_handle" {
                                data.session_handle = Some(val);
                            } else {
                                data.restore_token = Some(val);
                            }
                        }
                        let _ = (lib.sd_bus_message_exit_container)(msg);
                    }
                }
                ("devices", "u") => {
                    if (lib.sd_bus_message_enter_container)(msg, b'v' as c_char, c"u".as_ptr()) > 0 {
                        let mut val: u32 = 0;
                        if (lib.sd_bus_message_read_basic)(
                            msg,
                            b'u' as c_char,
                            (&raw mut val).cast(),
                        ) > 0
                        {
                            data.devices = Some(val);
                        }
                        let _ = (lib.sd_bus_message_exit_container)(msg);
                    }
                }
                ("streams", "a(ua{sv})") => {
                    if (lib.sd_bus_message_enter_container)(
                        msg,
                        b'v' as c_char,
                        c"a(ua{sv})".as_ptr(),
                    ) > 0
                    {
                        if (lib.sd_bus_message_enter_container)(
                            msg,
                            b'a' as c_char,
                            c"(ua{sv})".as_ptr(),
                        ) > 0
                        {
                            while (lib.sd_bus_message_enter_container)(
                                msg,
                                b'r' as c_char,
                                c"ua{sv}".as_ptr(),
                            ) > 0
                            {
                                let mut node_id: u32 = 0;
                                if (lib.sd_bus_message_read_basic)(
                                    msg,
                                    b'u' as c_char,
                                    (&raw mut node_id).cast(),
                                ) > 0
                                    && data.stream_node_id.is_none()
                                {
                                    data.stream_node_id = Some(node_id);
                                }
                                if (lib.sd_bus_message_enter_container)(
                                    msg,
                                    b'a' as c_char,
                                    c"{sv}".as_ptr(),
                                ) > 0
                                {
                                    while (lib.sd_bus_message_enter_container)(
                                        msg,
                                        b'e' as c_char,
                                        c"sv".as_ptr(),
                                    ) > 0
                                    {
                                        let mut sk_ptr: *const c_char = null();
                                        let read_sk = (lib.sd_bus_message_read_basic)(
                                            msg,
                                            b's' as c_char,
                                            (&raw mut sk_ptr).cast(),
                                        );
                                        if read_sk > 0
                                            && !sk_ptr.is_null()
                                            && CStr::from_ptr(sk_ptr).to_str() == Ok("size")
                                        {
                                            let mut stype: c_char = 0;
                                            let mut scontents: *const c_char = null();
                                            if (lib.sd_bus_message_peek_type)(
                                                msg,
                                                &mut stype,
                                                &mut scontents,
                                            ) > 0
                                                && !scontents.is_null()
                                                && CStr::from_ptr(scontents).to_str() == Ok("(ii)")
                                                && (lib.sd_bus_message_enter_container)(
                                                    msg,
                                                    b'v' as c_char,
                                                    c"(ii)".as_ptr(),
                                                ) > 0
                                            {
                                                if (lib.sd_bus_message_enter_container)(
                                                    msg,
                                                    b'r' as c_char,
                                                    c"ii".as_ptr(),
                                                ) > 0
                                                {
                                                    let mut w: i32 = 0;
                                                    let mut h: i32 = 0;
                                                    if (lib.sd_bus_message_read_basic)(
                                                        msg,
                                                        b'i' as c_char,
                                                        (&raw mut w).cast(),
                                                    ) > 0
                                                        && (lib.sd_bus_message_read_basic)(
                                                            msg,
                                                            b'i' as c_char,
                                                            (&raw mut h).cast(),
                                                        ) > 0
                                                        && w > 0
                                                        && h > 0
                                                        && data.stream_size.is_none()
                                                    {
                                                        data.stream_size =
                                                            Some([w as u32, h as u32]);
                                                    }
                                                    let _ = (lib.sd_bus_message_exit_container)(msg);
                                                }
                                                let _ = (lib.sd_bus_message_exit_container)(msg);
                                            } else {
                                                let _ = (lib.sd_bus_message_skip)(msg, c"v".as_ptr());
                                            }
                                        } else {
                                            let _ = (lib.sd_bus_message_skip)(msg, c"v".as_ptr());
                                        }
                                        let _ = (lib.sd_bus_message_exit_container)(msg);
                                    }
                                    let _ = (lib.sd_bus_message_exit_container)(msg);
                                }
                                let _ = (lib.sd_bus_message_exit_container)(msg);
                            }
                            let _ = (lib.sd_bus_message_exit_container)(msg);
                        }
                        let _ = (lib.sd_bus_message_exit_container)(msg);
                    }
                }
                _ => {
                    let _ = (lib.sd_bus_message_skip)(msg, c"v".as_ptr());
                }
            }
            let _ = (lib.sd_bus_message_exit_container)(msg);
        }
        let _ = (lib.sd_bus_message_exit_container)(msg);
    }
    Ok(data)
}

impl PortalBus {
    fn open_user() -> Result<Self> {
        let lib = libsdbus().context("libsystemd.so.0 not available")?;
        let mut raw = null_mut();
        let rc = unsafe { (lib.sd_bus_open_user)(&mut raw) };
        if rc < 0 || raw.is_null() {
            anyhow::bail!("sd_bus_open_user failed (rc={rc})");
        }
        unsafe {
            (lib.sd_bus_set_method_call_timeout)(raw, PORTAL_CALL_TIMEOUT_USEC);
        }
        Ok(Self { raw, lib })
    }

    fn expected_request_path(&self, handle_token: &str) -> Result<String> {
        let mut unique_ptr: *const c_char = null();
        let rc = unsafe { (self.lib.sd_bus_get_unique_name)(self.raw, &mut unique_ptr) };
        if rc < 0 || unique_ptr.is_null() {
            anyhow::bail!("sd_bus_get_unique_name failed (rc={rc})");
        }
        let unique = unsafe { CStr::from_ptr(unique_ptr) }.to_str()?;
        let sender = unique.trim_start_matches(':').replace('.', "_");
        Ok(format!(
            "/org/freedesktop/portal/desktop/request/{sender}/{handle_token}"
        ))
    }

    fn call_portal_request<F>(
        &self,
        iface: &CStr,
        member: &CStr,
        handle_token: &str,
        timeout: Duration,
        build_args: F,
    ) -> Result<Option<PortalResponseData>>
    where
        F: FnOnce(&'static LibSdBus, *mut c_void) -> Result<()>,
    {
        let expected_path = self.expected_request_path(handle_token)?;
        let rule = CString::new(format!(
            "type='signal',interface='org.freedesktop.portal.Request',member='Response',path='{expected_path}'"
        ))?;
        let mut slot_raw = null_mut();
        let rc = unsafe {
            (self.lib.sd_bus_add_match)(self.raw, &mut slot_raw, rule.as_ptr(), null(), null_mut())
        };
        if rc < 0 {
            anyhow::bail!("sd_bus_add_match failed (rc={rc})");
        }
        let _slot = PortalSlot {
            raw: slot_raw,
            lib: self.lib,
        };

        let mut call_raw = null_mut();
        let rc = unsafe {
            (self.lib.sd_bus_message_new_method_call)(
                self.raw,
                &mut call_raw,
                PORTAL_DEST.as_ptr(),
                PORTAL_PATH.as_ptr(),
                iface.as_ptr(),
                member.as_ptr(),
            )
        };
        if rc < 0 || call_raw.is_null() {
            anyhow::bail!("sd_bus_message_new_method_call failed (rc={rc})");
        }
        let call = PortalMsg {
            raw: call_raw,
            lib: self.lib,
        };
        build_args(self.lib, call.raw)?;

        let mut reply_raw = null_mut();
        let rc = unsafe {
            (self.lib.sd_bus_call)(
                self.raw,
                call.raw,
                PORTAL_CALL_TIMEOUT_USEC,
                null_mut(),
                &mut reply_raw,
            )
        };
        if rc < 0 || reply_raw.is_null() {
            anyhow::bail!("portal method {:?} failed (rc={rc})", member);
        }
        let reply = PortalMsg {
            raw: reply_raw,
            lib: self.lib,
        };
        let mut actual_path_ptr: *const c_char = null();
        let actual_path = if unsafe {
            (self.lib.sd_bus_message_read_basic)(
                reply.raw,
                b'o' as c_char,
                (&raw mut actual_path_ptr).cast(),
            )
        } > 0
            && !actual_path_ptr.is_null()
        {
            unsafe { CStr::from_ptr(actual_path_ptr) }
                .to_string_lossy()
                .into_owned()
        } else {
            expected_path
        };

        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let mut sig_raw = null_mut();
            let proc_rc = unsafe { (self.lib.sd_bus_process)(self.raw, &mut sig_raw) };
            if proc_rc < 0 {
                anyhow::bail!("sd_bus_process failed (rc={proc_rc})");
            }
            if proc_rc == 0 {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let wait_us = remaining.as_micros().min(100_000) as u64;
                if wait_us == 0 {
                    break;
                }
                let wait_rc = unsafe { (self.lib.sd_bus_wait)(self.raw, wait_us) };
                if wait_rc < 0 {
                    anyhow::bail!("sd_bus_wait failed (rc={wait_rc})");
                }
                continue;
            }
            let sig = PortalMsg {
                raw: sig_raw,
                lib: self.lib,
            };
            if sig.raw.is_null() {
                continue;
            }
            if unsafe {
                (self.lib.sd_bus_message_is_signal)(
                    sig.raw,
                    PORTAL_REQ_IFACE.as_ptr(),
                    c"Response".as_ptr(),
                )
            } == 0
            {
                continue;
            }
            let path_ptr = unsafe { (self.lib.sd_bus_message_get_path)(sig.raw) };
            if path_ptr.is_null()
                || unsafe { CStr::from_ptr(path_ptr) }.to_str() != Ok(actual_path.as_str())
            {
                continue;
            }
            return Ok(Some(parse_portal_response(self.lib, sig.raw)?));
        }
        Ok(None)
    }

    fn open_pipewire_remote(&self, session_handle: &CStr) -> Result<c_int> {
        let mut call_raw = null_mut();
        let rc = unsafe {
            (self.lib.sd_bus_message_new_method_call)(
                self.raw,
                &mut call_raw,
                PORTAL_DEST.as_ptr(),
                PORTAL_PATH.as_ptr(),
                PORTAL_SC_IFACE.as_ptr(),
                c"OpenPipeWireRemote".as_ptr(),
            )
        };
        if rc < 0 || call_raw.is_null() {
            anyhow::bail!("OpenPipeWireRemote new_method_call failed (rc={rc})");
        }
        let call = PortalMsg {
            raw: call_raw,
            lib: self.lib,
        };
        unsafe {
            if (self.lib.sd_bus_message_append_basic)(
                call.raw,
                b'o' as c_char,
                session_handle.as_ptr().cast(),
            ) < 0
            {
                anyhow::bail!("OpenPipeWireRemote append session_handle failed");
            }
        }
        append_portal_options(self.lib, call.raw, &[])?;
        let mut reply_raw = null_mut();
        let rc = unsafe {
            (self.lib.sd_bus_call)(
                self.raw,
                call.raw,
                PORTAL_CALL_TIMEOUT_USEC,
                null_mut(),
                &mut reply_raw,
            )
        };
        if rc < 0 || reply_raw.is_null() {
            anyhow::bail!("OpenPipeWireRemote call failed (rc={rc})");
        }
        let reply = PortalMsg {
            raw: reply_raw,
            lib: self.lib,
        };
        let mut borrowed_fd: c_int = -1;
        if unsafe {
            (self.lib.sd_bus_message_read_basic)(
                reply.raw,
                b'h' as c_char,
                (&raw mut borrowed_fd).cast(),
            )
        } <= 0
            || borrowed_fd < 0
        {
            anyhow::bail!("OpenPipeWireRemote returned invalid fd");
        }
        let dup_fd = unsafe { libc::dup(borrowed_fd) };
        if dup_fd < 0 {
            anyhow::bail!("dup(pw_fd) failed");
        }
        Ok(dup_fd)
    }

    fn rd_notify_pointer_motion(&self, session_handle: &CStr, dx: f64, dy: f64) -> Result<()> {
        let mut call_raw = null_mut();
        let rc = unsafe {
            (self.lib.sd_bus_message_new_method_call)(
                self.raw,
                &mut call_raw,
                PORTAL_DEST.as_ptr(),
                PORTAL_PATH.as_ptr(),
                PORTAL_RD_IFACE.as_ptr(),
                c"NotifyPointerMotion".as_ptr(),
            )
        };
        if rc < 0 || call_raw.is_null() {
            anyhow::bail!("NotifyPointerMotion alloc failed");
        }
        let call = PortalMsg {
            raw: call_raw,
            lib: self.lib,
        };
        unsafe {
            if (self.lib.sd_bus_message_append_basic)(
                call.raw,
                b'o' as c_char,
                session_handle.as_ptr().cast(),
            ) < 0
            {
                anyhow::bail!("append session_handle failed");
            }
        }
        append_portal_options(self.lib, call.raw, &[])?;
        unsafe {
            if (self.lib.sd_bus_message_append_basic)(call.raw, b'd' as c_char, (&raw const dx).cast()) < 0
                || (self.lib.sd_bus_message_append_basic)(
                    call.raw,
                    b'd' as c_char,
                    (&raw const dy).cast(),
                ) < 0
            {
                anyhow::bail!("append dx/dy failed");
            }
            let mut reply = null_mut();
            let rc = (self.lib.sd_bus_call)(self.raw, call.raw, 500_000, null_mut(), &mut reply);
            if !reply.is_null() {
                drop(PortalMsg { raw: reply, lib: self.lib });
            }
            if rc < 0 {
                anyhow::bail!("NotifyPointerMotion failed (rc={rc})");
            }
        }
        Ok(())
    }

    fn rd_notify_pointer_motion_abs(
        &self,
        session_handle: &CStr,
        stream: u32,
        x: f64,
        y: f64,
    ) -> Result<()> {
        let mut call_raw = null_mut();
        let rc = unsafe {
            (self.lib.sd_bus_message_new_method_call)(
                self.raw,
                &mut call_raw,
                PORTAL_DEST.as_ptr(),
                PORTAL_PATH.as_ptr(),
                PORTAL_RD_IFACE.as_ptr(),
                c"NotifyPointerMotionAbsolute".as_ptr(),
            )
        };
        if rc < 0 || call_raw.is_null() {
            anyhow::bail!("NotifyPointerMotionAbsolute alloc failed");
        }
        let call = PortalMsg {
            raw: call_raw,
            lib: self.lib,
        };
        unsafe {
            if (self.lib.sd_bus_message_append_basic)(
                call.raw,
                b'o' as c_char,
                session_handle.as_ptr().cast(),
            ) < 0
            {
                anyhow::bail!("append session_handle failed");
            }
        }
        append_portal_options(self.lib, call.raw, &[])?;
        unsafe {
            if (self.lib.sd_bus_message_append_basic)(
                call.raw,
                b'u' as c_char,
                (&raw const stream).cast(),
            ) < 0
                || (self.lib.sd_bus_message_append_basic)(
                    call.raw,
                    b'd' as c_char,
                    (&raw const x).cast(),
                ) < 0
                || (self.lib.sd_bus_message_append_basic)(
                    call.raw,
                    b'd' as c_char,
                    (&raw const y).cast(),
                ) < 0
            {
                anyhow::bail!("append abs motion args failed");
            }
            let mut reply = null_mut();
            let rc = (self.lib.sd_bus_call)(self.raw, call.raw, 500_000, null_mut(), &mut reply);
            if !reply.is_null() {
                drop(PortalMsg { raw: reply, lib: self.lib });
            }
            if rc < 0 {
                anyhow::bail!("NotifyPointerMotionAbsolute failed (rc={rc})");
            }
        }
        Ok(())
    }

    fn rd_notify_pointer_button(
        &self,
        session_handle: &CStr,
        button: i32,
        state: u32,
    ) -> Result<()> {
        let mut call_raw = null_mut();
        let rc = unsafe {
            (self.lib.sd_bus_message_new_method_call)(
                self.raw,
                &mut call_raw,
                PORTAL_DEST.as_ptr(),
                PORTAL_PATH.as_ptr(),
                PORTAL_RD_IFACE.as_ptr(),
                c"NotifyPointerButton".as_ptr(),
            )
        };
        if rc < 0 || call_raw.is_null() {
            anyhow::bail!("NotifyPointerButton alloc failed");
        }
        let call = PortalMsg {
            raw: call_raw,
            lib: self.lib,
        };
        unsafe {
            if (self.lib.sd_bus_message_append_basic)(
                call.raw,
                b'o' as c_char,
                session_handle.as_ptr().cast(),
            ) < 0
            {
                anyhow::bail!("append session_handle failed");
            }
        }
        append_portal_options(self.lib, call.raw, &[])?;
        unsafe {
            if (self.lib.sd_bus_message_append_basic)(
                call.raw,
                b'i' as c_char,
                (&raw const button).cast(),
            ) < 0
                || (self.lib.sd_bus_message_append_basic)(
                    call.raw,
                    b'u' as c_char,
                    (&raw const state).cast(),
                ) < 0
            {
                anyhow::bail!("append pointer button args failed");
            }
            let mut reply = null_mut();
            let rc = (self.lib.sd_bus_call)(self.raw, call.raw, 500_000, null_mut(), &mut reply);
            if !reply.is_null() {
                drop(PortalMsg { raw: reply, lib: self.lib });
            }
            if rc < 0 {
                anyhow::bail!("NotifyPointerButton failed (rc={rc})");
            }
        }
        Ok(())
    }

    fn rd_notify_pointer_axis_discrete(
        &self,
        session_handle: &CStr,
        axis: u32,
        steps: i32,
    ) -> Result<()> {
        let mut call_raw = null_mut();
        let rc = unsafe {
            (self.lib.sd_bus_message_new_method_call)(
                self.raw,
                &mut call_raw,
                PORTAL_DEST.as_ptr(),
                PORTAL_PATH.as_ptr(),
                PORTAL_RD_IFACE.as_ptr(),
                c"NotifyPointerAxisDiscrete".as_ptr(),
            )
        };
        if rc < 0 || call_raw.is_null() {
            anyhow::bail!("NotifyPointerAxisDiscrete alloc failed");
        }
        let call = PortalMsg {
            raw: call_raw,
            lib: self.lib,
        };
        unsafe {
            if (self.lib.sd_bus_message_append_basic)(
                call.raw,
                b'o' as c_char,
                session_handle.as_ptr().cast(),
            ) < 0
            {
                anyhow::bail!("append session_handle failed");
            }
        }
        append_portal_options(self.lib, call.raw, &[])?;
        unsafe {
            if (self.lib.sd_bus_message_append_basic)(
                call.raw,
                b'u' as c_char,
                (&raw const axis).cast(),
            ) < 0
                || (self.lib.sd_bus_message_append_basic)(
                    call.raw,
                    b'i' as c_char,
                    (&raw const steps).cast(),
                ) < 0
            {
                anyhow::bail!("append axis args failed");
            }
            let mut reply = null_mut();
            let rc = (self.lib.sd_bus_call)(self.raw, call.raw, 500_000, null_mut(), &mut reply);
            if !reply.is_null() {
                drop(PortalMsg { raw: reply, lib: self.lib });
            }
            if rc < 0 {
                anyhow::bail!("NotifyPointerAxisDiscrete failed (rc={rc})");
            }
        }
        Ok(())
    }

    fn rd_notify_keyboard_keycode(
        &self,
        session_handle: &CStr,
        keycode: i32,
        state: u32,
    ) -> Result<()> {
        let mut call_raw = null_mut();
        let rc = unsafe {
            (self.lib.sd_bus_message_new_method_call)(
                self.raw,
                &mut call_raw,
                PORTAL_DEST.as_ptr(),
                PORTAL_PATH.as_ptr(),
                PORTAL_RD_IFACE.as_ptr(),
                c"NotifyKeyboardKeycode".as_ptr(),
            )
        };
        if rc < 0 || call_raw.is_null() {
            anyhow::bail!("NotifyKeyboardKeycode alloc failed");
        }
        let call = PortalMsg {
            raw: call_raw,
            lib: self.lib,
        };
        unsafe {
            if (self.lib.sd_bus_message_append_basic)(
                call.raw,
                b'o' as c_char,
                session_handle.as_ptr().cast(),
            ) < 0
            {
                anyhow::bail!("append session_handle failed");
            }
        }
        append_portal_options(self.lib, call.raw, &[])?;
        unsafe {
            if (self.lib.sd_bus_message_append_basic)(
                call.raw,
                b'i' as c_char,
                (&raw const keycode).cast(),
            ) < 0
                || (self.lib.sd_bus_message_append_basic)(
                    call.raw,
                    b'u' as c_char,
                    (&raw const state).cast(),
                ) < 0
            {
                anyhow::bail!("append keycode args failed");
            }
            let mut reply = null_mut();
            let rc = (self.lib.sd_bus_call)(self.raw, call.raw, 500_000, null_mut(), &mut reply);
            if !reply.is_null() {
                drop(PortalMsg { raw: reply, lib: self.lib });
            }
            if rc < 0 {
                anyhow::bail!("NotifyKeyboardKeycode failed (rc={rc})");
            }
        }
        Ok(())
    }
}

struct WaylandPortalSession {
    bus: PortalBus,
    session_handle: CString,
    stream_node_id: u32,
    stream_size: [u32; 2],
    pw_fd: c_int,
    has_remote_desktop: bool,
}

impl Drop for WaylandPortalSession {
    fn drop(&mut self) {
        if self.pw_fd >= 0 {
            unsafe {
                libc::close(self.pw_fd);
            }
            self.pw_fd = -1;
        }
    }
}

static ACTIVE_WAYLAND_PORTAL: Mutex<Option<Arc<Mutex<WaylandPortalSession>>>> = Mutex::new(None);

fn open_portal_combined(
    bus: PortalBus,
    draw_mouse: bool,
    restore_token: Option<&str>,
) -> std::result::Result<WaylandPortalSession, PortalBlockReason> {
    let h1 = next_portal_token("rd_create");
    let s1 = next_portal_token("rd_sess");
    let resp1 = bus
        .call_portal_request(
            PORTAL_RD_IFACE,
            c"CreateSession",
            &h1,
            Duration::from_secs(5),
            |lib, msg| {
                append_portal_options(
                    lib,
                    msg,
                    &[
                        ("handle_token", PortalVariant::Str(&h1)),
                        ("session_handle_token", PortalVariant::Str(&s1)),
                    ],
                )
            },
        )
        .map_err(|e| PortalBlockReason::Unavailable(e.to_string()))?
        .ok_or(PortalBlockReason::ApprovalTimeout)?;
    match resp1.code {
        0 => {}
        1 => return Err(PortalBlockReason::UserCancelled),
        2 => return Err(PortalBlockReason::Inhibited),
        other => {
            return Err(PortalBlockReason::Unavailable(format!(
                "RemoteDesktop.CreateSession code={other}"
            )));
        }
    }
    let session_handle_str = resp1
        .session_handle
        .ok_or_else(|| PortalBlockReason::Unavailable("missing session_handle".into()))?;
    let session_handle = CString::new(session_handle_str.as_str())
        .map_err(|e| PortalBlockReason::Unavailable(e.to_string()))?;

    let h2 = next_portal_token("rd_dev");
    let resp2 = bus
        .call_portal_request(
            PORTAL_RD_IFACE,
            c"SelectDevices",
            &h2,
            Duration::from_secs(5),
            |lib, msg| {
                unsafe {
                    if (lib.sd_bus_message_append_basic)(
                        msg,
                        b'o' as c_char,
                        session_handle.as_ptr().cast(),
                    ) < 0
                    {
                        anyhow::bail!("append session_handle failed");
                    }
                }
                let mut opts = vec![
                    ("handle_token", PortalVariant::Str(&h2)),
                    ("types", PortalVariant::U32(3)), // keyboard | pointer
                    ("persist_mode", PortalVariant::U32(2)),
                ];
                if let Some(tok) = restore_token {
                    opts.push(("restore_token", PortalVariant::Str(tok)));
                }
                append_portal_options(lib, msg, &opts)
            },
        )
        .map_err(|e| PortalBlockReason::Unavailable(e.to_string()))?
        .ok_or(PortalBlockReason::ApprovalTimeout)?;
    if resp2.code != 0 {
        return Err(if resp2.code == 1 {
            PortalBlockReason::UserCancelled
        } else {
            PortalBlockReason::Inhibited
        });
    }

    let h3 = next_portal_token("sc_src");
    let cursor_mode = if draw_mouse { 2 } else { 1 };
    let resp3 = bus
        .call_portal_request(
            PORTAL_SC_IFACE,
            c"SelectSources",
            &h3,
            Duration::from_secs(5),
            |lib, msg| {
                unsafe {
                    if (lib.sd_bus_message_append_basic)(
                        msg,
                        b'o' as c_char,
                        session_handle.as_ptr().cast(),
                    ) < 0
                    {
                        anyhow::bail!("append session_handle failed");
                    }
                }
                append_portal_options(
                    lib,
                    msg,
                    &[
                        ("handle_token", PortalVariant::Str(&h3)),
                        ("types", PortalVariant::U32(1)), // monitor
                        ("multiple", PortalVariant::Bool(false)),
                        ("cursor_mode", PortalVariant::U32(cursor_mode)),
                        ("persist_mode", PortalVariant::U32(2)),
                    ],
                )
            },
        )
        .map_err(|e| PortalBlockReason::Unavailable(e.to_string()))?
        .ok_or(PortalBlockReason::ApprovalTimeout)?;
    if resp3.code != 0 {
        return Err(if resp3.code == 1 {
            PortalBlockReason::UserCancelled
        } else {
            PortalBlockReason::Inhibited
        });
    }

    let h4 = next_portal_token("rd_start");
    let resp4 = bus
        .call_portal_request(
            PORTAL_RD_IFACE,
            c"Start",
            &h4,
            Duration::from_secs(15),
            |lib, msg| {
                unsafe {
                    if (lib.sd_bus_message_append_basic)(
                        msg,
                        b'o' as c_char,
                        session_handle.as_ptr().cast(),
                    ) < 0
                        || (lib.sd_bus_message_append_basic)(msg, b's' as c_char, c"".as_ptr().cast())
                            < 0
                    {
                        anyhow::bail!("append RemoteDesktop.Start args failed");
                    }
                }
                append_portal_options(lib, msg, &[("handle_token", PortalVariant::Str(&h4))])
            },
        )
        .map_err(|e| PortalBlockReason::Unavailable(e.to_string()))?
        .ok_or(PortalBlockReason::ApprovalTimeout)?;
    match resp4.code {
        0 => {}
        1 => return Err(PortalBlockReason::UserCancelled),
        2 => return Err(PortalBlockReason::Inhibited),
        other => {
            return Err(PortalBlockReason::Unavailable(format!(
                "RemoteDesktop.Start code={other}"
            )));
        }
    }
    if let Some(tok) = resp4.restore_token.as_deref() {
        save_portal_restore_token(tok);
    }
    let stream_node_id = resp4
        .stream_node_id
        .ok_or_else(|| PortalBlockReason::Unavailable("portal returned no PipeWire stream".into()))?;
    let stream_size = resp4.stream_size.unwrap_or([1920, 1080]);
    let pw_fd = bus
        .open_pipewire_remote(&session_handle)
        .map_err(|e| PortalBlockReason::Unavailable(e.to_string()))?;
    let has_remote_desktop = resp4.devices.unwrap_or(3) != 0;
    eprintln!(
        "[piulink-linux] Wayland Portal 会话就绪 (RemoteDesktop={has_remote_desktop}, node_id={stream_node_id}, size={}x{}, restore_token={})",
        stream_size[0],
        stream_size[1],
        resp4.restore_token.is_some()
    );
    Ok(WaylandPortalSession {
        bus,
        session_handle,
        stream_node_id,
        stream_size,
        pw_fd,
        has_remote_desktop,
    })
}

fn open_portal_screencast_only(
    bus: PortalBus,
    draw_mouse: bool,
    restore_token: Option<&str>,
) -> std::result::Result<WaylandPortalSession, PortalBlockReason> {
    let h1 = next_portal_token("sc_create");
    let s1 = next_portal_token("sc_sess");
    let resp1 = bus
        .call_portal_request(
            PORTAL_SC_IFACE,
            c"CreateSession",
            &h1,
            Duration::from_secs(5),
            |lib, msg| {
                append_portal_options(
                    lib,
                    msg,
                    &[
                        ("handle_token", PortalVariant::Str(&h1)),
                        ("session_handle_token", PortalVariant::Str(&s1)),
                    ],
                )
            },
        )
        .map_err(|e| PortalBlockReason::Unavailable(e.to_string()))?
        .ok_or(PortalBlockReason::ApprovalTimeout)?;
    if resp1.code != 0 {
        return Err(if resp1.code == 1 {
            PortalBlockReason::UserCancelled
        } else {
            PortalBlockReason::Inhibited
        });
    }
    let session_handle_str = resp1
        .session_handle
        .ok_or_else(|| PortalBlockReason::Unavailable("missing session_handle".into()))?;
    let session_handle = CString::new(session_handle_str.as_str())
        .map_err(|e| PortalBlockReason::Unavailable(e.to_string()))?;

    let h2 = next_portal_token("sc_src");
    let cursor_mode = if draw_mouse { 2 } else { 1 };
    let resp2 = bus
        .call_portal_request(
            PORTAL_SC_IFACE,
            c"SelectSources",
            &h2,
            Duration::from_secs(5),
            |lib, msg| {
                unsafe {
                    if (lib.sd_bus_message_append_basic)(
                        msg,
                        b'o' as c_char,
                        session_handle.as_ptr().cast(),
                    ) < 0
                    {
                        anyhow::bail!("append session_handle failed");
                    }
                }
                let mut opts = vec![
                    ("handle_token", PortalVariant::Str(&h2)),
                    ("types", PortalVariant::U32(1)),
                    ("multiple", PortalVariant::Bool(false)),
                    ("cursor_mode", PortalVariant::U32(cursor_mode)),
                    ("persist_mode", PortalVariant::U32(2)),
                ];
                if let Some(tok) = restore_token {
                    opts.push(("restore_token", PortalVariant::Str(tok)));
                }
                append_portal_options(lib, msg, &opts)
            },
        )
        .map_err(|e| PortalBlockReason::Unavailable(e.to_string()))?
        .ok_or(PortalBlockReason::ApprovalTimeout)?;
    if resp2.code != 0 {
        return Err(if resp2.code == 1 {
            PortalBlockReason::UserCancelled
        } else {
            PortalBlockReason::Inhibited
        });
    }

    let h3 = next_portal_token("sc_start");
    let resp3 = bus
        .call_portal_request(
            PORTAL_SC_IFACE,
            c"Start",
            &h3,
            Duration::from_secs(15),
            |lib, msg| {
                unsafe {
                    if (lib.sd_bus_message_append_basic)(
                        msg,
                        b'o' as c_char,
                        session_handle.as_ptr().cast(),
                    ) < 0
                        || (lib.sd_bus_message_append_basic)(msg, b's' as c_char, c"".as_ptr().cast())
                            < 0
                    {
                        anyhow::bail!("append ScreenCast.Start args failed");
                    }
                }
                append_portal_options(lib, msg, &[("handle_token", PortalVariant::Str(&h3))])
            },
        )
        .map_err(|e| PortalBlockReason::Unavailable(e.to_string()))?
        .ok_or(PortalBlockReason::ApprovalTimeout)?;
    if resp3.code != 0 {
        return Err(if resp3.code == 1 {
            PortalBlockReason::UserCancelled
        } else {
            PortalBlockReason::Inhibited
        });
    }
    if let Some(tok) = resp3.restore_token.as_deref() {
        save_portal_restore_token(tok);
    }
    let stream_node_id = resp3
        .stream_node_id
        .ok_or_else(|| PortalBlockReason::Unavailable("portal returned no PipeWire stream".into()))?;
    let stream_size = resp3.stream_size.unwrap_or([1920, 1080]);
    let pw_fd = bus
        .open_pipewire_remote(&session_handle)
        .map_err(|e| PortalBlockReason::Unavailable(e.to_string()))?;
    eprintln!(
        "[piulink-linux] Wayland ScreenCast 会话就绪 (node_id={stream_node_id}, size={}x{})",
        stream_size[0], stream_size[1]
    );
    Ok(WaylandPortalSession {
        bus,
        session_handle,
        stream_node_id,
        stream_size,
        pw_fd,
        has_remote_desktop: false,
    })
}

fn open_wayland_portal_session(
    draw_mouse: bool,
) -> std::result::Result<Arc<Mutex<WaylandPortalSession>>, PortalBlockReason> {
    if let Some(summary) = super::linux_unlock::locked_console_summary() {
        return Err(PortalBlockReason::ScreenLocked(summary));
    }
    let restore_token = load_portal_restore_token();
    let bus = PortalBus::open_user().map_err(|e| PortalBlockReason::Unavailable(e.to_string()))?;
    let session = match open_portal_combined(bus, draw_mouse, restore_token.as_deref()) {
        Ok(s) => s,
        Err(PortalBlockReason::Unavailable(msg)) => {
            eprintln!("[piulink-linux] RemoteDesktop 门户不可用（{msg}），尝试回退至 ScreenCast 门户");
            let sc_bus =
                PortalBus::open_user().map_err(|e| PortalBlockReason::Unavailable(e.to_string()))?;
            open_portal_screencast_only(sc_bus, draw_mouse, restore_token.as_deref())?
        }
        Err(err) => return Err(err),
    };
    let shared = Arc::new(Mutex::new(session));
    if let Ok(mut guard) = ACTIVE_WAYLAND_PORTAL.lock() {
        *guard = Some(Arc::clone(&shared));
    }
    Ok(shared)
}

struct WaylandPortalInput {
    session: Arc<Mutex<WaylandPortalSession>>,
    video: [u32; 2],
    error_streak: u32,
    muted_until: Option<Instant>,
    warned_error: bool,
}

impl WaylandPortalInput {
    fn new(session: Arc<Mutex<WaylandPortalSession>>, video: [u32; 2]) -> Self {
        Self {
            session,
            video,
            error_streak: 0,
            muted_until: None,
            warned_error: false,
        }
    }

    fn run_portal_op<F>(&mut self, op: F)
    where
        F: FnOnce(&WaylandPortalSession) -> Result<()>,
    {
        if self.muted_until.is_some_and(|until| Instant::now() < until) {
            return;
        }
        let Ok(guard) = self.session.lock() else {
            return;
        };
        match op(&guard) {
            Ok(()) => {
                self.error_streak = 0;
            }
            Err(err) => {
                self.error_streak = self.error_streak.saturating_add(1);
                if self.error_streak >= 3 {
                    self.muted_until = Some(Instant::now() + Duration::from_secs(10));
                    if !self.warned_error {
                        self.warned_error = true;
                        eprintln!(
                            "[piulink-linux] Wayland RemoteDesktop 输入连续失败，已熔断 10 秒: {err}"
                        );
                    }
                }
            }
        }
    }
}

impl InputSink for WaylandPortalInput {
    fn mouse_move_rel(&mut self, dx: i16, dy: i16) {
        self.run_portal_op(|s| {
            s.bus
                .rd_notify_pointer_motion(&s.session_handle, f64::from(dx), f64::from(dy))
        });
    }

    fn mouse_move_abs(&mut self, x: i16, y: i16, ref_w: i16, ref_h: i16) {
        if ref_w <= 0 || ref_h <= 0 {
            return;
        }
        let video = self.video;
        self.run_portal_op(|s| {
            let scale = (f64::from(video[0]) / f64::from(s.stream_size[0].max(1)))
                .min(f64::from(video[1]) / f64::from(s.stream_size[1].max(1)));
            let abs_x = map_abs_axis(x, ref_w, s.stream_size[0].max(1), video[0], scale);
            let abs_y = map_abs_axis(y, ref_h, s.stream_size[1].max(1), video[1], scale);
            s.bus.rd_notify_pointer_motion_abs(
                &s.session_handle,
                s.stream_node_id,
                f64::from(abs_x),
                f64::from(abs_y),
            )
        });
    }

    fn mouse_button(&mut self, down: bool, button: u8) {
        let ev_btn = button_to_evdev(button);
        let state = u32::from(down);
        self.run_portal_op(|s| {
            s.bus
                .rd_notify_pointer_button(&s.session_handle, ev_btn, state)
        });
    }

    fn mouse_scroll(&mut self, clicks: i16) {
        if clicks == 0 {
            return;
        }
        let steps = -i32::from(clicks.clamp(-64, 64));
        self.run_portal_op(|s| {
            s.bus
                .rd_notify_pointer_axis_discrete(&s.session_handle, 0, steps)
        });
    }

    fn mouse_scroll_horizontal(&mut self, clicks: i16) {
        if clicks == 0 {
            return;
        }
        let steps = i32::from(clicks.clamp(-64, 64));
        self.run_portal_op(|s| {
            s.bus
                .rd_notify_pointer_axis_discrete(&s.session_handle, 1, steps)
        });
    }

    fn input_text(&mut self, text: &str) -> bool {
        type_unicode(self, text)
    }

    fn key_event(&mut self, vk_code: u16, down: bool) {
        let Some(keycode) = vk_to_evdev_keycode(vk_code) else {
            return;
        };
        let state = u32::from(down);
        self.run_portal_op(|s| {
            s.bus
                .rd_notify_keyboard_keycode(&s.session_handle, keycode, state)
        });
    }
}

#[repr(C)]
struct UinputInputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
struct UinputSetup {
    id: UinputInputId,
    name: [c_char; 80],
    ff_effects_max: u32,
}

#[repr(C)]
struct LinuxInputEvent {
    tv_sec: libc::time_t,
    tv_usec: libc::suseconds_t,
    type_: u16,
    code: u16,
    value: i32,
}

const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
const UI_SET_RELBIT: libc::c_ulong = 0x4004_5566;
const UI_SET_ABSBIT: libc::c_ulong = 0x4004_5567;
const UI_DEV_CREATE: libc::c_ulong = 0x5501;
const UI_DEV_DESTROY: libc::c_ulong = 0x5502;
const UI_DEV_SETUP: libc::c_ulong = 0x405c_5503;
const UI_ABS_SETUP: libc::c_ulong = 0x401c_5504;

#[repr(C)]
struct InputAbsInfo {
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

#[repr(C)]
struct UinputAbsSetup {
    code: u16,
    absinfo: InputAbsInfo,
}

// Share the authenticated controller packet decoder, sequence handling,
// and slot lifetime with the portable macOS backend.
#[path = "../../../integration/macos-host/src/gamepad_input.rs"]
mod gamepad_input;

#[derive(Default)]
struct LinuxPads([Option<fs::File>; gamepad_input::MAX_GAMEPADS]);

const PAD_BUTTONS: &[(u32, u16)] = &[
    (0x0010, 0x13b), (0x0020, 0x13a), // Start, Select
    (0x0040, 0x13d), (0x0080, 0x13e), // Thumb sticks
    (0x0100, 0x136), (0x0200, 0x137), // Shoulders
    (0x0400, 0x13c),                 // Guide
    (0x1000, 0x130), (0x2000, 0x131), (0x4000, 0x133), (0x8000, 0x134),
];
const PAD_AXES: &[(u16, i32, i32)] = &[
    (0, -32768, 32767), (1, -32768, 32767), (2, 0, 255),
    (3, -32768, 32767), (4, -32768, 32767), (5, 0, 255),
    (16, -1, 1), (17, -1, 1),
];

fn pad_axes(report: &gamepad_input::GamepadReport) -> [i32; 8] {
    let [lx, ly, rx, ry] = report.sticks;
    let pressed = |bit: u32| i32::from(report.buttons & bit != 0);
    [
        i32::from(lx), i32::from(ly.saturating_neg()), i32::from(report.triggers[0]),
        i32::from(rx), i32::from(ry.saturating_neg()), i32::from(report.triggers[1]),
        pressed(8) - pressed(4), pressed(2) - pressed(1),
    ]
}

impl gamepad_input::GamepadSink for LinuxPads {
    fn attach(&mut self, slot: usize) -> std::io::Result<()> {
        use std::os::unix::{fs::OpenOptionsExt, io::AsRawFd};
        let file = fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK)
            .open("/dev/uinput")?;
        let fd = file.as_raw_fd();
        let check = |rc| if rc < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) };
        // SAFETY: each ioctl receives the integer or matching repr(C) struct
        // required by the Linux uinput ABI. The owned descriptor stays open.
        unsafe {
            check(libc::ioctl(fd, UI_SET_EVBIT as _, 1 as c_int))?;
            check(libc::ioctl(fd, UI_SET_EVBIT as _, 3 as c_int))?;
            for &(_, key) in PAD_BUTTONS {
                check(libc::ioctl(fd, UI_SET_KEYBIT as _, key as c_int))?;
            }
            for &(code, minimum, maximum) in PAD_AXES {
                let setup = UinputAbsSetup {
                    code,
                    absinfo: InputAbsInfo { value: 0, minimum, maximum, fuzz: 0, flat: 0, resolution: 0 },
                };
                check(libc::ioctl(fd, UI_SET_ABSBIT as _, code as c_int))?;
                check(libc::ioctl(fd, UI_ABS_SETUP as _, &setup))?;
            }
            let mut setup = UinputSetup {
                id: UinputInputId { bustype: 0x06, vendor: 0x1234, product: 0x5679, version: 1 },
                name: [0; 80],
                ff_effects_max: 0,
            };
            for (dst, ch) in setup.name.iter_mut().zip(format!("PiuLink Gamepad {}", slot + 1).bytes()) {
                *dst = ch as c_char;
            }
            check(libc::ioctl(fd, UI_DEV_SETUP as _, &setup))?;
            check(libc::ioctl(fd, UI_DEV_CREATE as _))?;
        }
        self.0[slot] = Some(file);
        Ok(())
    }

    fn report(&mut self, slot: usize, report: &gamepad_input::GamepadReport) -> std::io::Result<()> {
        let file = self.0[slot].as_mut().ok_or_else(|| std::io::Error::other("missing gamepad"))?;
        let mut events = Vec::with_capacity(20);
        let mut emit = |type_, code, value| events.push(LinuxInputEvent {
            tv_sec: 0, tv_usec: 0, type_, code, value,
        });
        for &(mask, code) in PAD_BUTTONS {
            emit(1, code, i32::from(report.buttons & mask != 0));
        }
        for (&(code, _, _), value) in PAD_AXES.iter().zip(pad_axes(report)) {
            emit(3, code, value);
        }
        emit(0, 0, 0); // SYN_REPORT
        // Write the contiguous array directly to the kernel, like UinputSink.
        use std::os::fd::AsRawFd;
        let size = std::mem::size_of_val(events.as_slice());
        let n = unsafe { libc::write(file.as_raw_fd(), events.as_ptr().cast(), size) };
        if n < 0 { return Err(std::io::Error::last_os_error()); }
        if n as usize != size { return Err(std::io::Error::other("short gamepad write")); }
        Ok(())
    }

    fn detach(&mut self, slot: usize) {
        // uinput destroys the virtual device when the final fd closes.
        self.0[slot] = None;
    }
}

pub(crate) fn gamepad_handler() -> impl FnMut(u32, &[u8]) -> bool {
    let enabled = env::var("PIULINK_GAMEPAD").as_deref() != Ok("off");
    let mut pads = gamepad_input::GamepadInput::new(LinuxPads::default());
    let mut reported = false;
    move |sequence, packet| enabled && match pads.handle_packet(sequence, packet) {
        Ok(handled) => handled,
        Err(e) => {
            if !reported {
                eprintln!("PiuLink virtual gamepad unavailable: {e}");
                reported = true;
            }
            true
        }
    }
}

#[test]
fn linux_gamepad_writes_complete_events_and_releases_slot_without_uinput() {
    use gamepad_input::GamepadSink;
    use std::io::{Read, Seek};
    let mut file = tempfile::tempfile().unwrap();
    let mut pads = LinuxPads::default();
    pads.0[0] = Some(file.try_clone().unwrap());
    let report = gamepad_input::GamepadReport {
        buttons: 0x1000, triggers: [37, 202], sticks: [-42, -81, 100, 0],
    };
    pads.report(0, &report).unwrap();
    pads.detach(0);
    assert!(pads.report(0, &report).is_err());
    file.rewind().unwrap();
    let mut data = Vec::new();
    file.read_to_end(&mut data).unwrap();
    let stride = std::mem::size_of::<LinuxInputEvent>();
    assert_eq!(data.len(), (PAD_BUTTONS.len() + PAD_AXES.len() + 1) * stride);
    let events: Vec<_> = data.chunks_exact(stride).map(|raw| {
        let tail = &raw[stride-8..];
        (u16::from_ne_bytes(tail[..2].try_into().unwrap()),
            u16::from_ne_bytes(tail[2..4].try_into().unwrap()),
            i32::from_ne_bytes(tail[4..].try_into().unwrap()))
    }).collect();
    assert!(events.contains(&(1, 0x130, 1)));
    assert!(events.contains(&(3, 0, -42)));
    assert!(events.contains(&(3, 1, 81)));
    assert_eq!(events.last(), Some(&(0, 0, 0)));
}

#[test]
fn xinput_axes_preserve_triggers_and_flip_y_without_overflow() {
    let report = gamepad_input::GamepadReport {
        buttons: 9, triggers: [4, 255], sticks: [-17, i16::MIN, 18, 19],
    };
    assert_eq!(pad_axes(&report), [-17, 32767, 4, 18, -19, 255, 1, -1]);
}

struct UinputSink {
    fd: c_int,
}

impl UinputSink {
    fn try_open() -> Option<Self> {
        let fd = unsafe {
            libc::open(
                c"/dev/uinput".as_ptr(),
                libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return None;
        }
        unsafe {
            let ok = libc::ioctl(fd, UI_SET_EVBIT as _, 0x01 as c_int) >= 0 // EV_KEY
                && libc::ioctl(fd, UI_SET_EVBIT as _, 0x02 as c_int) >= 0 // EV_REL
                && libc::ioctl(fd, UI_SET_EVBIT as _, 0x03 as c_int) >= 0 // EV_ABS
                && libc::ioctl(fd, UI_SET_RELBIT as _, 0x00 as c_int) >= 0 // REL_X
                && libc::ioctl(fd, UI_SET_RELBIT as _, 0x01 as c_int) >= 0 // REL_Y
                && libc::ioctl(fd, UI_SET_RELBIT as _, 0x06 as c_int) >= 0 // REL_HWHEEL
                && libc::ioctl(fd, UI_SET_RELBIT as _, 0x08 as c_int) >= 0 // REL_WHEEL
                && libc::ioctl(fd, UI_SET_ABSBIT as _, 0x00 as c_int) >= 0 // ABS_X
                && libc::ioctl(fd, UI_SET_ABSBIT as _, 0x01 as c_int) >= 0; // ABS_Y
            if !ok {
                libc::close(fd);
                return None;
            }
            for abs_code in [0x00u16, 0x01u16] {
                let abs_setup = UinputAbsSetup {
                    code: abs_code,
                    absinfo: InputAbsInfo {
                        value: 0,
                        minimum: 0,
                        maximum: 32767,
                        fuzz: 0,
                        flat: 0,
                        resolution: 0,
                    },
                };
                let _ = libc::ioctl(fd, UI_ABS_SETUP as _, &abs_setup);
            }
            for btn in [0x110, 0x111, 0x112, 0x113, 0x114] {
                let _ = libc::ioctl(fd, UI_SET_KEYBIT as _, btn as c_int);
            }
            for key in 1..=248 {
                let _ = libc::ioctl(fd, UI_SET_KEYBIT as _, key as c_int);
            }
            let mut setup = UinputSetup {
                id: UinputInputId {
                    bustype: 0x06, // BUS_VIRTUAL
                    vendor: 0x1234,
                    product: 0x5678,
                    version: 1,
                },
                name: [0; 80],
                ff_effects_max: 0,
            };
            let label = b"PiuLink Virtual Input";
            for (dst, &src) in setup.name.iter_mut().zip(label.iter()) {
                *dst = src as c_char;
            }
            if libc::ioctl(fd, UI_DEV_SETUP as _, &setup) < 0
                || libc::ioctl(fd, UI_DEV_CREATE as _) < 0
            {
                libc::close(fd);
                return None;
            }
        }
        eprintln!("[piulink-linux] 已启用 /dev/uinput 虚拟键鼠输入");
        Some(Self { fd })
    }

    fn emit(&self, type_: u16, code: u16, value: i32) {
        let ev = LinuxInputEvent {
            tv_sec: 0,
            tv_usec: 0,
            type_,
            code,
            value,
        };
        let syn = LinuxInputEvent {
            tv_sec: 0,
            tv_usec: 0,
            type_: 0,
            code: 0,
            value: 0,
        };
        unsafe {
            let _ = libc::write(
                self.fd,
                (&raw const ev).cast(),
                std::mem::size_of::<LinuxInputEvent>(),
            );
            let _ = libc::write(
                self.fd,
                (&raw const syn).cast(),
                std::mem::size_of::<LinuxInputEvent>(),
            );
        }
    }
}

impl Drop for UinputSink {
    fn drop(&mut self) {
        if self.fd >= 0 {
            unsafe {
                let _ = libc::ioctl(self.fd, UI_DEV_DESTROY as _);
                libc::close(self.fd);
            }
            self.fd = -1;
        }
    }
}

impl InputSink for UinputSink {
    fn mouse_move_rel(&mut self, dx: i16, dy: i16) {
        if dx != 0 {
            self.emit(0x02, 0x00, i32::from(dx));
        }
        if dy != 0 {
            self.emit(0x02, 0x01, i32::from(dy));
        }
    }

    fn mouse_move_abs(&mut self, x: i16, y: i16, ref_w: i16, ref_h: i16) {
        if ref_w <= 0 || ref_h <= 0 {
            return;
        }
        let ax = ((i64::from(x).clamp(0, i64::from(ref_w)) * 32767) / i64::from(ref_w)) as i32;
        let ay = ((i64::from(y).clamp(0, i64::from(ref_h)) * 32767) / i64::from(ref_h)) as i32;
        let ev_x = LinuxInputEvent {
            tv_sec: 0,
            tv_usec: 0,
            type_: 0x03,
            code: 0x00,
            value: ax,
        };
        let ev_y = LinuxInputEvent {
            tv_sec: 0,
            tv_usec: 0,
            type_: 0x03,
            code: 0x01,
            value: ay,
        };
        let syn = LinuxInputEvent {
            tv_sec: 0,
            tv_usec: 0,
            type_: 0,
            code: 0,
            value: 0,
        };
        unsafe {
            let sz = std::mem::size_of::<LinuxInputEvent>();
            let _ = libc::write(self.fd, (&raw const ev_x).cast(), sz);
            let _ = libc::write(self.fd, (&raw const ev_y).cast(), sz);
            let _ = libc::write(self.fd, (&raw const syn).cast(), sz);
        }
    }

    fn mouse_button(&mut self, down: bool, button: u8) {
        self.emit(0x01, button_to_evdev(button) as u16, i32::from(down));
    }

    fn mouse_scroll(&mut self, clicks: i16) {
        if clicks != 0 {
            self.emit(0x02, 0x08, i32::from(clicks.clamp(-64, 64)));
        }
    }

    fn mouse_scroll_horizontal(&mut self, clicks: i16) {
        if clicks != 0 {
            self.emit(0x02, 0x06, i32::from(clicks.clamp(-64, 64)));
        }
    }

    fn input_text(&mut self, text: &str) -> bool {
        type_unicode(self, text)
    }

    fn key_event(&mut self, vk_code: u16, down: bool) {
        if let Some(keycode) = vk_to_evdev_keycode(vk_code) {
            self.emit(0x01, keycode as u16, i32::from(down));
        }
    }
}

fn gst_element_available(element: &str) -> bool {
    find_in_path("gst-inspect-1.0")
        .and_then(|bin| {
            Command::new(bin)
                .arg(element)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .ok()
        })
        .is_some_and(|st| st.success())
}

fn resolve_gstreamer_encoder_preference(codec: VideoCodec, preferred_enc: &str) -> Result<String> {
    let trimmed = preferred_enc.trim();
    if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("auto") {
        if trimmed.eq_ignore_ascii_case("software") || trimmed.eq_ignore_ascii_case("cpu") {
            return Ok(match codec {
                VideoCodec::H264 => "x264enc".into(),
                VideoCodec::Hevc => "x265enc".into(),
            });
        }
        validate_explicit_encoder(trimmed, codec)?;
        let known = matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "x264enc"
                | "x265enc"
                | "vah264enc"
                | "vah265enc"
                | "nvh264enc"
                | "nvh265enc"
                | "libx264"
                | "libx265"
                | "h264_vaapi"
                | "hevc_vaapi"
                | "h264_nvenc"
                | "hevc_nvenc"
        );
        if !known {
            anyhow::bail!(
                "unsupported explicit GStreamer encoder '{trimmed}' for {:?}; expected one of x264enc/x265enc/vah264enc/vah265enc/nvh264enc/nvh265enc",
                codec
            );
        }
        return Ok(trimmed.to_string());
    }
    static GST_VA_H264: OnceLock<bool> = OnceLock::new();
    static GST_VA_H265: OnceLock<bool> = OnceLock::new();
    match codec {
        VideoCodec::H264 => {
            if find_vaapi_render_device().is_some()
                && *GST_VA_H264.get_or_init(|| gst_element_available("vah264enc"))
            {
                return Ok("vah264enc".into());
            }
            Ok("x264enc".into())
        }
        VideoCodec::Hevc => {
            if find_vaapi_render_device().is_some()
                && *GST_VA_H265.get_or_init(|| gst_element_available("vah265enc"))
            {
                return Ok("vah265enc".into());
            }
            Ok("x265enc".into())
        }
    }
}

fn build_gstreamer_pipewire_args(
    req: &VideoCaptureRequest,
    pw_fd: c_int,
    node_id: u32,
    preferred_enc: &str,
) -> Result<Vec<String>> {
    let fps = req.fps.max(1);
    let gop = (fps / 2).max(15);
    let bitrate = req.bitrate_kbps.max(500);
    let enc_choice = resolve_gstreamer_encoder_preference(req.codec, preferred_enc)?;
    let use_va = enc_choice.contains("vaapi") || enc_choice == "vah264enc" || enc_choice == "vah265enc";
    let use_nv = enc_choice.contains("nvenc") || enc_choice == "nvh264enc" || enc_choice == "nvh265enc";
    let pix_fmt = if use_va { "NV12" } else { "I420" };

    let mut args = vec![
        "-q".to_string(),
        "pipewiresrc".into(),
        format!("fd={pw_fd}"),
        format!("path={node_id}"),
        "do-timestamp=true".into(),
        "keepalive-time=1000".into(),
        "!".into(),
        "videoconvert".into(),
        "!".into(),
        "videoscale".into(),
        "!".into(),
        "videorate".into(),
        "!".into(),
        format!(
            "video/x-raw,format={pix_fmt},width={},height={},framerate={fps}/1",
            req.width, req.height
        ),
        "!".into(),
    ];

    match req.codec {
        VideoCodec::Hevc => {
            if use_nv {
                args.extend([
                    "nvh265enc".into(),
                    "preset=low-latency-hq".into(),
                    "zerolatency=true".into(),
                    "bframes=0".into(),
                    "aud=true".into(),
                    format!("bitrate={bitrate}"),
                    format!("gop-size={gop}"),
                ]);
            } else if use_va {
                args.extend([
                    "vah265enc".into(),
                    format!("bitrate={bitrate}"),
                    "rate-control=cbr".into(),
                    "b-frames=0".into(),
                    "aud=true".into(),
                    format!("key-int-max={gop}"),
                ]);
            } else {
                args.extend([
                    "x265enc".into(),
                    "tune=zerolatency".into(),
                    "speed-preset=ultrafast".into(),
                    "option-string=aud=1:bframes=0:repeat-headers=1".into(),
                    format!("bitrate={bitrate}"),
                    format!("key-int-max={gop}"),
                ]);
            }
            args.extend([
                "!".into(),
                "h265parse".into(),
                "config-interval=-1".into(),
                "!".into(),
                "video/x-h265,stream-format=byte-stream,alignment=au".into(),
            ]);
        }
        VideoCodec::H264 => {
            if use_nv {
                args.extend([
                    "nvh264enc".into(),
                    "preset=low-latency-hq".into(),
                    "zerolatency=true".into(),
                    "bframes=0".into(),
                    "aud=true".into(),
                    format!("bitrate={bitrate}"),
                    format!("gop-size={gop}"),
                ]);
            } else if use_va {
                args.extend([
                    "vah264enc".into(),
                    format!("bitrate={bitrate}"),
                    "rate-control=cbr".into(),
                    "b-frames=0".into(),
                    "aud=true".into(),
                    format!("key-int-max={gop}"),
                ]);
            } else {
                args.extend([
                    "x264enc".into(),
                    "tune=zerolatency".into(),
                    "speed-preset=ultrafast".into(),
                    format!("bitrate={bitrate}"),
                    format!("key-int-max={gop}"),
                    "bframes=0".into(),
                    "aud=true".into(),
                    "byte-stream=true".into(),
                ]);
            }
            args.extend([
                "!".into(),
                "h264parse".into(),
                "config-interval=-1".into(),
                "!".into(),
                "video/x-h264,stream-format=byte-stream,alignment=au".into(),
            ]);
        }
    }

    args.extend(["!".into(), "fdsink".into(), "fd=1".into()]);
    Ok(args)
}

fn find_cjk_diagnostic_font() -> Option<String> {
    static CJK_FONT: OnceLock<Option<String>> = OnceLock::new();
    CJK_FONT
        .get_or_init(|| {
            if let Some(fc_list) = find_in_path("fc-list") {
                if let Ok(out) = Command::new(fc_list)
                    .args([":lang=zh", "-f", "%{file}\n"])
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                {
                    if out.status.success() {
                        for line in String::from_utf8_lossy(&out.stdout).lines() {
                            let path = line.trim();
                            if !path.is_empty() && Path::new(path).is_file() {
                                return Some(path.to_string());
                            }
                        }
                    }
                }
            }
            const CJK_CANDIDATES: [&str; 6] = [
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Medium.ttc",
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
                "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
                "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
            ];
            CJK_CANDIDATES
                .into_iter()
                .find(|p| Path::new(p).is_file())
                .map(String::from)
        })
        .clone()
}

fn find_latin_diagnostic_font() -> Option<&'static str> {
    const CANDIDATES: [&str; 3] = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
    ];
    CANDIDATES.into_iter().find(|p| Path::new(p).is_file())
}

fn escape_drawtext_value(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            ':' => out.push_str("\\:"),
            '%' => out.push_str("\\%"),
            '\r' | '\n' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

fn ffmpeg_has_drawtext(ffmpeg: &Path) -> bool {
    static HAS_DRAWTEXT: OnceLock<bool> = OnceLock::new();
    *HAS_DRAWTEXT.get_or_init(|| {
        Command::new(ffmpeg)
            .args(["-hide_banner", "-filters"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .is_some_and(|o| {
                o.status.success() && String::from_utf8_lossy(&o.stdout).contains(" drawtext ")
            })
    })
}

fn spawn_diagnostic_slate_annexb(
    req: &VideoCaptureRequest,
    ffmpeg: &str,
    preferred_enc: &str,
    title_zh: &str,
    subtitle_zh: &str,
    title_en: &str,
    subtitle_en: &str,
) -> Result<Child> {
    let (encoder, muxer) = resolve_ffmpeg_encoder_choice(preferred_enc, req.codec, |codec| {
        detect_ffmpeg_hw_encoder(Path::new(ffmpeg), codec)
    })?;
    let fps = req.fps.clamp(1, 30);
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-loglevel", "error", "-fflags", "nobuffer", "-flags", "low_delay"]);
    if encoder.ends_with("_vaapi") {
        if let Some(vaapi_dev) = find_vaapi_render_device() {
            cmd.args(["-vaapi_device", &vaapi_dev]);
        }
    }
    cmd.args([
        "-re",
        "-f",
        "lavfi",
        "-i",
        &format!("color=c=#182438:s={}x{}:r={fps}", req.width, req.height),
    ]);
    let has_dt = ffmpeg_has_drawtext(Path::new(ffmpeg));
    let base_vf = if has_dt {
        if let Some(cjk_font) = find_cjk_diagnostic_font() {
            let safe_title = escape_drawtext_value(title_zh);
            let safe_sub = escape_drawtext_value(subtitle_zh);
            let safe_font = escape_drawtext_value(&cjk_font);
            format!(
                "drawbox=x=0:y=0:w=iw:h=8:color=#3b82f6:t=fill,drawtext=fontfile='{safe_font}':text='{safe_title}':fontcolor=white:fontsize=38:x=(w-text_w)/2:y=(h-text_h)/2-30,drawtext=fontfile='{safe_font}':text='{safe_sub}':fontcolor=#cbd5e1:fontsize=22:x=(w-text_w)/2:y=(h-text_h)/2+26"
            )
        } else if let Some(latin_font) = find_latin_diagnostic_font() {
            let safe_title = escape_drawtext_value(title_en);
            let safe_sub = escape_drawtext_value(subtitle_en);
            let safe_font = escape_drawtext_value(latin_font);
            format!(
                "drawbox=x=0:y=0:w=iw:h=8:color=#3b82f6:t=fill,drawtext=fontfile='{safe_font}':text='{safe_title}':fontcolor=white:fontsize=36:x=(w-text_w)/2:y=(h-text_h)/2-28,drawtext=fontfile='{safe_font}':text='{safe_sub}':fontcolor=#cbd5e1:fontsize=22:x=(w-text_w)/2:y=(h-text_h)/2+24"
            )
        } else {
            "drawbox=x=0:y=0:w=iw:h=12:color=#3b82f6:t=fill,drawbox=x=iw/4:y=ih/2-4:w=iw/2:h=8:color=#64748b:t=fill".to_string()
        }
    } else {
        "drawbox=x=0:y=0:w=iw:h=12:color=#3b82f6:t=fill,drawbox=x=iw/4:y=ih/2-4:w=iw/2:h=8:color=#64748b:t=fill".to_string()
    };
    if encoder.ends_with("_vaapi") {
        cmd.args(["-vf", &format!("{base_vf},format=nv12,hwupload")]);
    } else {
        cmd.args(["-vf", &base_vf, "-pix_fmt", "yuv420p"]);
    }
    cmd.args(build_ffmpeg_encoder_args(
        &encoder,
        req.codec,
        req.bitrate_kbps.min(4_000),
        fps,
    ));
    cmd.args(["-flush_packets", "1", "-max_delay", "0", "-f", muxer, "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
        .with_context(|| format!("failed to spawn Wayland diagnostic slate ({ffmpeg})"))
}

fn build_gstreamer_args(
    req: &VideoCaptureRequest,
    use_testsrc: bool,
    draw_mouse: bool,
    preferred_enc: &str,
) -> Vec<String> {
    let fps = req.fps.max(1);
    let gop = (fps / 2).max(15);
    let bitrate = req.bitrate_kbps.max(500);
    let mut args = vec!["-q".to_string()];

    if use_testsrc {
        args.extend([
            "videotestsrc".into(),
            "is-live=true".into(),
            "pattern=smpte".into(),
        ]);
    } else if env::var("PIULINK_CAPTURE_SOURCE")
        .map(|v| v.eq_ignore_ascii_case("pipewire"))
        .unwrap_or(false)
    {
        args.extend(["pipewiresrc".into(), "do-timestamp=true".into()]);
    } else {
        let use_damage = matches!(env::var("PIULINK_XIMAGESRC_DAMAGE").as_deref(), Ok("1"));
        args.extend([
            "ximagesrc".into(),
            format!("use-damage={}", if use_damage { "true" } else { "false" }),
            format!("show-pointer={}", if draw_mouse { "true" } else { "false" }),
        ]);
        if let Some([x, y, w, h, width, height]) = x11_region() {
            if let Some(path) = env::var_os("PIULINK_X11_REGION") {
                let _ = fs::remove_file(PathBuf::from(path).with_extension("ack"));
            }
            args.extend([
                "!".into(), "videocrop".into(), "name=piulink_screen".into(),
                format!("left={x}"), format!("top={y}"),
                format!("right={}", width - w - x), format!("bottom={}", height - h - y),
            ]);
        }
    }

    args.extend([
        "!".into(),
        format!("video/x-raw,framerate={fps}/1"),
        "!".into(),
        "videoscale".into(),
        "!".into(),
        "videoconvert".into(),
        "!".into(),
        format!(
            "video/x-raw,format=I420,width={},height={}",
            req.width, req.height
        ),
        "!".into(),
    ]);

    match req.codec {
        VideoCodec::Hevc => {
            if preferred_enc.contains("nvenc") || preferred_enc == "nvh265enc" {
                args.extend([
                    "nvh265enc".into(),
                    "preset=low-latency-hq".into(),
                    "zerolatency=true".into(),
                    "bframes=0".into(),
                    "aud=true".into(),
                    format!("bitrate={bitrate}"),
                    format!("gop-size={gop}"),
                ]);
            } else if preferred_enc.contains("vaapi") || preferred_enc == "vah265enc" {
                args.extend([
                    "vah265enc".into(),
                    format!("bitrate={bitrate}"),
                    "rate-control=cbr".into(),
                    "b-frames=0".into(),
                    "aud=true".into(),
                    format!("key-int-max={gop}"),
                ]);
            } else {
                args.extend([
                    "x265enc".into(),
                    "tune=zerolatency".into(),
                    "speed-preset=ultrafast".into(),
                    "option-string=aud=1:bframes=0:repeat-headers=1".into(),
                    format!("bitrate={bitrate}"),
                    format!("key-int-max={gop}"),
                ]);
            }
            args.extend([
                "!".into(),
                "h265parse".into(),
                "config-interval=-1".into(),
                "!".into(),
                "video/x-h265,stream-format=byte-stream,alignment=au".into(),
            ]);
        }
        VideoCodec::H264 => {
            if preferred_enc.contains("nvenc") || preferred_enc == "nvh264enc" {
                args.extend([
                    "nvh264enc".into(),
                    "preset=low-latency-hq".into(),
                    "zerolatency=true".into(),
                    "bframes=0".into(),
                    "aud=true".into(),
                    format!("bitrate={bitrate}"),
                    format!("gop-size={gop}"),
                ]);
            } else if preferred_enc.contains("vaapi") || preferred_enc == "vah264enc" {
                args.extend([
                    "vah264enc".into(),
                    format!("bitrate={bitrate}"),
                    "rate-control=cbr".into(),
                    "b-frames=0".into(),
                    "aud=true".into(),
                    format!("key-int-max={gop}"),
                ]);
            } else {
                args.extend([
                    "x264enc".into(),
                    "tune=zerolatency".into(),
                    "speed-preset=ultrafast".into(),
                    format!("bitrate={bitrate}"),
                    format!("key-int-max={gop}"),
                    "bframes=0".into(),
                    "aud=true".into(),
                    "byte-stream=true".into(),
                ]);
            }
            args.extend([
                "!".into(),
                "h264parse".into(),
                "config-interval=-1".into(),
                "!".into(),
                "video/x-h264,stream-format=byte-stream,alignment=au".into(),
            ]);
        }
    }

    args.extend(["!".into(), "fdsink".into(), "fd=1".into()]);
    args
}

/// Raises `CAP_SYS_ADMIN` into the inheritable + ambient capability sets right before `execve`
/// so that an unprivileged `piulink-stream-host` binary carrying `cap_sys_admin+p` can delegate
/// DRM/KMS framebuffer capture strictly to the `ffmpeg -f kmsgrab` child process.
#[cfg(target_os = "linux")]
fn raise_cap_sys_admin_ambient() {
    #[repr(C)]
    struct CapHeader {
        version: u32,
        pid: i32,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CapData {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }
    const LINUX_CAPABILITY_VERSION_3: u32 = 0x2008_0522;
    const CAP_SYS_ADMIN: u32 = 21;
    const CAP_SYS_ADMIN_MASK: u32 = 1u32 << CAP_SYS_ADMIN;
    const PR_CAP_AMBIENT: libc::c_int = 47;
    const PR_CAP_AMBIENT_RAISE: libc::c_ulong = 2;

    let mut hdr = CapHeader {
        version: LINUX_CAPABILITY_VERSION_3,
        pid: 0,
    };
    let mut data = [CapData::default(); 2];
    unsafe {
        if libc::syscall(libc::SYS_capget, &mut hdr as *mut CapHeader, data.as_mut_ptr()) != 0 {
            return;
        }
        if (data[0].permitted & CAP_SYS_ADMIN_MASK) == 0 {
            return;
        }
        data[0].inheritable |= CAP_SYS_ADMIN_MASK;
        if libc::syscall(libc::SYS_capset, &mut hdr as *mut CapHeader, data.as_ptr()) != 0 {
            return;
        }
        let _ = libc::prctl(
            PR_CAP_AMBIENT,
            PR_CAP_AMBIENT_RAISE,
            CAP_SYS_ADMIN as libc::c_ulong,
            0 as libc::c_ulong,
            0 as libc::c_ulong,
        );
    }
}

fn wake_linux_display_dpms() {
    let needs_wake = fs::read_dir("/sys/class/drm").ok().is_some_and(|entries| {
        entries.flatten().any(|entry| {
            let p = entry.path();
            let status = fs::read_to_string(p.join("status")).unwrap_or_default();
            let dpms = fs::read_to_string(p.join("dpms")).unwrap_or_default();
            status.trim() == "connected" && !dpms.trim().eq_ignore_ascii_case("On")
        })
    });
    if !needs_wake {
        return;
    }
    let _ = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.gnome.Mutter.DisplayConfig",
            "--object-path",
            "/org/gnome/Mutter/DisplayConfig",
            "--method",
            "org.freedesktop.DBus.Properties.Set",
            "org.gnome.Mutter.DisplayConfig",
            "PowerSaveMode",
            "<int32 0>",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    std::thread::sleep(Duration::from_millis(350));
}

fn find_kms_dri_card() -> Option<String> {
    let entries = fs::read_dir("/sys/class/drm").ok()?;
    let mut fallback: Option<String> = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((card, _)) = name.split_once('-') else {
            continue;
        };
        if !card.starts_with("card") || !card[4..].chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let p = entry.path();
        let status = fs::read_to_string(p.join("status")).unwrap_or_default();
        if status.trim() != "connected" {
            continue;
        }
        let dev = format!("/dev/dri/{card}");
        if !Path::new(&dev).exists() {
            continue;
        }
        let enabled = fs::read_to_string(p.join("enabled")).unwrap_or_default();
        if enabled.trim() == "enabled" {
            return Some(dev);
        }
        if fallback.is_none() {
            fallback = Some(dev);
        }
    }
    fallback
}

fn vaapi_meets_realtime(
    ffmpeg: &Path,
    encoder: &str,
    width: u32,
    height: u32,
    fps: u32,
) -> bool {
    use std::collections::HashMap;
    if !encoder.ends_with("_vaapi") || u64::from(width) * u64::from(height) < 1920 * 1080 || fps < 45 {
        return true;
    }
    #[derive(Clone, Copy)]
    struct ProbeCacheEntry {
        ok: bool,
        expires_at: Option<Instant>,
    }
    static CACHE: OnceLock<Mutex<HashMap<(String, u32, u32, u32), ProbeCacheEntry>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (encoder.to_string(), width, height, fps);
    let now = Instant::now();
    if let Ok(guard) = cache.lock() {
        if let Some(entry) = guard.get(&key) {
            if entry.expires_at.is_none_or(|exp| now < exp) {
                return entry.ok;
            }
        }
    }
    let Some(render_dev) = find_vaapi_render_device() else {
        return true;
    };
    const PROBE_FRAMES: u32 = 24;
    const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
    const TRANSIENT_FAIL_TTL: Duration = Duration::from_secs(60);
    let safe_vaapi_driver = env::var("LIBVA_DRIVER_NAME")
        .ok()
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 32
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        });
    let mut cmd = Command::new(ffmpeg);
    cmd.env_clear();
    cmd.env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin");
    if let Some(drv) = safe_vaapi_driver {
        cmd.env("LIBVA_DRIVER_NAME", drv);
    }
    let started = Instant::now();
    let spawn_res = cmd
        .args([
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc2=size={width}x{height}:rate={fps}"),
            "-frames:v",
            &PROBE_FRAMES.to_string(),
            "-vaapi_device",
            &render_dev,
            "-vf",
            "format=nv12,hwupload",
            "-c:v",
            encoder,
            "-bf",
            "0",
            "-rc_mode",
            "VBR",
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let (status_ok, transient_failure) = match spawn_res {
        Ok(mut child) => loop {
            match child.try_wait() {
                Ok(Some(status)) => break (status.success(), !status.success()),
                Ok(None) => {
                    if started.elapsed() >= PROBE_TIMEOUT {
                        let _ = child.kill();
                        let _ = child.wait();
                        break (false, true);
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break (false, true);
                }
            }
        },
        Err(_) => (false, true),
    };
    let elapsed_ms = started.elapsed().as_millis() as u64;
    // Budget for 24 frames at target fps + 250ms ffmpeg/VA-API init overhead.
    // Slow VCN 1.0 iGPUs (e.g. AMD Picasso/Raven 2 at 2560x1600) take >1200ms here
    // and would accumulate severe frame backlog at 60fps; fall back to zerolatency libx264.
    let budget_ms = (u64::from(PROBE_FRAMES) * 1000 / u64::from(fps.max(1))) * 125 / 100 + 250;
    let ok = status_ok && elapsed_ms <= budget_ms;
    let entry = ProbeCacheEntry {
        ok,
        expires_at: if transient_failure {
            Some(Instant::now() + TRANSIENT_FAIL_TTL)
        } else {
            None
        },
    };
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, entry);
    }
    ok
}

fn spawn_kmsgrab_annexb(
    req: &VideoCaptureRequest,
    ffmpeg: &str,
    preferred_enc: &str,
) -> Option<Child> {
    use std::os::unix::process::CommandExt;

    wake_linux_display_dpms();
    let card = find_kms_dri_card()?;
    let (mut encoder, muxer) = resolve_ffmpeg_encoder_choice(preferred_enc, req.codec, |codec| {
        detect_ffmpeg_hw_encoder(Path::new(ffmpeg), codec)
    })
    .ok()?;
    let trusted_ffmpeg = resolve_trusted_system_ffmpeg()?;
    if Path::new(ffmpeg) != Path::new(&trusted_ffmpeg) {
        return None;
    }
    let fps = req.fps.max(1);
    let auto_encoder = preferred_enc.trim().is_empty() || preferred_enc.eq_ignore_ascii_case("auto");
    if auto_encoder
        && encoder == "h264_vaapi"
        && !vaapi_meets_realtime(Path::new(&trusted_ffmpeg), &encoder, req.width, req.height, fps)
    {
        eprintln!(
            "[piulink-linux] VA-API ({encoder}) 在 {}x{}@{}fps 下低于实时帧率，已自动切换至低延迟 libx264 编码",
            req.width, req.height, fps
        );
        encoder = "libx264".to_string();
    }
    let safe_vaapi_driver = env::var("LIBVA_DRIVER_NAME")
        .ok()
        .filter(|v| !v.is_empty() && v.len() <= 32 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'));
    let mut cmd = Command::new(&trusted_ffmpeg);
    // Ambient capabilities across execve do NOT set AT_SECURE in ld.so(8); clear inherited
    // environment so LD_PRELOAD / LD_LIBRARY_PATH / LIBVA_DRIVERS_PATH cannot be injected.
    cmd.env_clear();
    cmd.env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin");
    if let Some(drv) = safe_vaapi_driver {
        cmd.env("LIBVA_DRIVER_NAME", drv);
    }
    cmd.args([
        "-loglevel",
        "error",
        "-fflags",
        "nobuffer",
        "-flags",
        "low_delay",
        "-device",
        &card,
        "-f",
        "kmsgrab",
        "-framerate",
        &fps.to_string(),
        "-i",
        "-",
    ]);
    if encoder.ends_with("_vaapi") {
        cmd.args([
            "-vf",
            &format!(
                "hwmap=derive_device=vaapi,scale_vaapi=w={}:h={}:format=nv12",
                req.width, req.height
            ),
        ]);
    } else {
        cmd.args([
            "-vf",
            &format!(
                "hwmap=derive_device=vaapi,scale_vaapi=w={}:h={}:format=nv12,hwdownload,format=nv12",
                req.width, req.height
            ),
        ]);
    }
    cmd.args(build_ffmpeg_encoder_args(
        &encoder,
        req.codec,
        req.bitrate_kbps,
        fps,
    ));
    cmd.args(["-flush_packets", "1", "-max_delay", "0", "-f", muxer, "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    cmd.process_group(0);
    #[cfg(target_os = "linux")]
    unsafe {
        cmd.pre_exec(|| {
            raise_cap_sys_admin_ambient();
            Ok(())
        });
    }
    let mut child = cmd.spawn().ok()?;
    std::thread::sleep(Duration::from_millis(180));
    match child.try_wait() {
        Ok(Some(_)) => None,
        Ok(None) => Some(child),
        Err(_) => None,
    }
}

impl LinuxHostBackend {
    fn spawn_video_process(&self, req: &VideoCaptureRequest, mut control: Option<&mut Option<super::linux_gst::Encoder>>) -> Result<Child> {
        use std::os::unix::process::CommandExt;
        let live_env = sync_graphical_env();
        let explicit_ffmpeg = env::var("PIULINK_FFMPEG")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let has_display_env = env::var("DISPLAY")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .is_some()
            || live_env.contains_key("DISPLAY");
        let display = env::var("DISPLAY")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| live_env.get("DISPLAY").cloned())
            .unwrap_or_else(|| ":0.0".into());
        let preferred_enc = env::var("PIULINK_ENCODER").unwrap_or_else(|_| {
            let name = ENCODER_SETTINGS.get().map_or("", |(name, _)| name.as_str());
            match (name, req.codec) {
                ("vaapi", VideoCodec::H264) => "h264_vaapi",
                ("vaapi", VideoCodec::Hevc) => "hevc_vaapi",
                ("nvenc", VideoCodec::H264) => "h264_nvenc",
                ("nvenc", VideoCodec::Hevc) => "hevc_nvenc",
                _ => name,
            }.to_owned()
        });
        let capture_source = env::var("PIULINK_CAPTURE_SOURCE").unwrap_or_default();
        let force_kmsgrab = capture_source.eq_ignore_ascii_case("kmsgrab");
        let force_x11grab = capture_source.eq_ignore_ascii_case("x11grab");
        let use_pipewire = capture_source.eq_ignore_ascii_case("pipewire");

        if force_kmsgrab {
            if let Some(trusted_ffmpeg) = resolve_trusted_system_ffmpeg() {
                if let Some(child) = spawn_kmsgrab_annexb(req, &trusted_ffmpeg, &preferred_enc) {
                    eprintln!("[piulink-linux] 已启用 DRM/KMS 硬件采集（kmsgrab）");
                    return Ok(child);
                }
            } else {
                eprintln!("[piulink-linux] 拒绝启用 kmsgrab：未找到受 root 保护的系统 /usr/bin/ffmpeg");
            }
        }
        let wayland_active = is_wayland_session();
        let use_testsrc = capture_source.eq_ignore_ascii_case("testsrc")
            || (!use_pipewire
                && !force_x11grab
                && !wayland_active
                && !has_display_env
                && !can_open_x11_display(&display));
        let draw_mouse_bool = matches!(env::var("PIULINK_DRAW_MOUSE").as_deref(), Ok("1"));

        // On Wayland (e.g. Ubuntu 26.10 / GNOME 51 where Xorg is removed and DISPLAY=:0 is
        // rootless Xwayland), x11grab returns 100% black frames. Prefer xdg-desktop-portal
        // (RemoteDesktop + ScreenCast with persist_mode=2) -> PipeWire -> GStreamer.
        if !use_testsrc && !force_x11grab && (wayland_active || use_pipewire) {
            if let Some(gst) = find_in_path("gst-launch-1.0") {
                if find_in_path("gst-inspect-1.0").is_some()
                    && !gst_element_available("pipewiresrc")
                {
                    eprintln!(
                        "[piulink-linux] Wayland 录屏缺少 pipewiresrc 插件，请执行: sudo apt install gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-ugly"
                    );
                    let ffmpeg = explicit_ffmpeg.unwrap_or_else(resolve_media_helper);
                    return spawn_diagnostic_slate_annexb(
                        req,
                        &ffmpeg,
                        &preferred_enc,
                        "缺少 Wayland PipeWire 插件",
                        "请运行: sudo apt install gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-ugly",
                        "PiuLink Linux Wayland",
                        "Install: sudo apt install gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-ugly",
                    );
                }
                match open_wayland_portal_session(draw_mouse_bool) {
                    Ok(session_arc) => {
                        let (inherited_fd, node_id) = {
                            let guard = session_arc.lock().unwrap_or_else(|e| e.into_inner());
                            let dup_fd = unsafe { libc::dup(guard.pw_fd) };
                            (dup_fd, guard.stream_node_id)
                        };
                        if inherited_fd >= 0 {
                            let args = match build_gstreamer_pipewire_args(
                                req,
                                inherited_fd,
                                node_id,
                                &preferred_enc,
                            ) {
                                Ok(args) => args,
                                Err(err) => {
                                    unsafe {
                                        libc::close(inherited_fd);
                                    }
                                    return Err(err);
                                }
                            };
                            if let Some(live) = control.as_deref_mut() {
                                match super::linux_gst::spawn(&args, req.fps, &live_env) {
                                    Ok((child, encoder)) => {
                                        unsafe { libc::close(inherited_fd); }
                                        *live = Some(encoder);
                                        return Ok(child);
                                    }
                                    Err(err) => eprintln!("GStreamer live control unavailable: {err}"),
                                }
                            }
                            let mut cmd = Command::new(&gst);
                            cmd.process_group(0)
                                .envs(&live_env)
                                .args(&args)
                                .stdin(Stdio::null())
                                .stdout(Stdio::piped())
                                .stderr(Stdio::inherit());
                            let spawned = cmd.spawn();
                            unsafe {
                                libc::close(inherited_fd);
                            }
                            match spawned {
                                Ok(mut child) => {
                                    // Brief early-exit diagnostic check (B391-03) so bad GStreamer
                                    // pipelines surface immediately instead of falling through to
                                    // black x11grab on Wayland.
                                    std::thread::sleep(Duration::from_millis(80));
                                    if let Ok(Some(status)) = child.try_wait() {
                                        eprintln!(
                                            "[piulink-linux] GStreamer PipeWire 管线启动后立即退出 ({status})，请安装插件: sudo apt install gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-ugly | {} {}",
                                            gst.display(),
                                            args.join(" ")
                                        );
                                        let ffmpeg =
                                            explicit_ffmpeg.unwrap_or_else(resolve_media_helper);
                                        return spawn_diagnostic_slate_annexb(
                                            req,
                                            &ffmpeg,
                                            &preferred_enc,
                                            "Wayland 录屏管线启动失败",
                                            "请运行: sudo apt install gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-ugly",
                                            "PiuLink Linux Wayland",
                                            "Install: sudo apt install gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-ugly",
                                        );
                                    } else {
                                        return Ok(child);
                                    }
                                }
                                Err(err) => {
                                    eprintln!(
                                        "[piulink-linux] GStreamer PipeWire 启动失败（{}）: {err}",
                                        gst.display()
                                    );
                                    let ffmpeg =
                                        explicit_ffmpeg.unwrap_or_else(resolve_media_helper);
                                    return spawn_diagnostic_slate_annexb(
                                        req,
                                        &ffmpeg,
                                        &preferred_enc,
                                        "Wayland 录屏管线启动失败",
                                        "请运行: sudo apt install gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-ugly",
                                        "PiuLink Linux Wayland",
                                        "Install: sudo apt install gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-ugly",
                                    );
                                }
                            }
                        } else {
                            eprintln!(
                                "[piulink-linux] PipeWire FD 复制失败，无法启动 Wayland 录屏管线"
                            );
                            let ffmpeg = explicit_ffmpeg.unwrap_or_else(resolve_media_helper);
                            return spawn_diagnostic_slate_annexb(
                                req,
                                &ffmpeg,
                                &preferred_enc,
                                "Wayland PipeWire 通道异常",
                                "请运行: sudo apt install gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-ugly",
                                "PiuLink Linux Wayland",
                                "PipeWire stream fd error; install gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-ugly",
                            );
                        }
                    }
                    Err(reason) => {
                        eprintln!("[piulink-linux] {}", reason.chinese_log());
                        let ffmpeg = explicit_ffmpeg.unwrap_or_else(resolve_media_helper);
                        if let Some(child) = spawn_kmsgrab_annexb(req, &ffmpeg, &preferred_enc) {
                            eprintln!(
                                "[piulink-linux] Wayland 录屏门户暂不可用/锁屏，已自动切换为 DRM/KMS 硬件采集"
                            );
                            return Ok(child);
                        }
                        let (zh_title, zh_sub) = reason.slate_zh();
                        let (en_title, en_sub) = reason.slate_en();
                        return spawn_diagnostic_slate_annexb(
                            req,
                            &ffmpeg,
                            &preferred_enc,
                            zh_title,
                            zh_sub,
                            en_title,
                            en_sub,
                        );
                    }
                }
            } else {
                eprintln!(
                    "[piulink-linux] Wayland 录屏需要 gst-launch-1.0 与 pipewiresrc，未检测到 GStreamer，正在输出诊断提示画面"
                );
                let ffmpeg = explicit_ffmpeg.unwrap_or_else(resolve_media_helper);
                return spawn_diagnostic_slate_annexb(
                    req,
                    &ffmpeg,
                    &preferred_enc,
                    "缺少 Wayland 录屏组件",
                    "请运行: sudo apt install gstreamer1.0-tools gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-ugly",
                    "PiuLink Linux Wayland",
                    "Install: sudo apt install gstreamer1.0-tools gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-ugly",
                );
            }
        }

        // Prefer live control where GStreamer can provide the requested source and codec.
        // Respect explicit FFmpeg selection, KMS capture and the original CLI fallbacks.
        if !force_kmsgrab && explicit_ffmpeg.is_none() {
            if let Some(live) = control.as_deref_mut() {
                if let Ok(selected) = resolve_gstreamer_encoder_preference(req.codec, &preferred_enc) {
                    let args = build_gstreamer_args(req, use_testsrc, draw_mouse_bool, &selected);
                    match super::linux_gst::spawn(&args, req.fps, &live_env) {
                        Ok((child, encoder)) => {
                            *live = Some(encoder);
                            return Ok(child);
                        }
                        Err(err) => eprintln!("GStreamer live control unavailable: {err}"),
                    }
                }
            }
        }

        if (use_pipewire || (explicit_ffmpeg.is_none() && find_in_path("ffmpeg").is_none()))
            && find_in_path("gst-launch-1.0").is_some()
        {
            if let Some(gst) = find_in_path("gst-launch-1.0") {
                let args = build_gstreamer_args(req, use_testsrc, draw_mouse_bool, &preferred_enc);
                let mut cmd = Command::new(&gst);
                cmd.process_group(0)
                    .envs(&live_env)
                    .args(&args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::inherit());
                return cmd.spawn().with_context(|| {
                    format!(
                        "failed to spawn GStreamer Linux capture/encoder ({})",
                        gst.display()
                    )
                });
            }
        }

        let ffmpeg = explicit_ffmpeg.unwrap_or_else(resolve_media_helper);

        let (encoder, muxer) = resolve_ffmpeg_encoder_choice(&preferred_enc, req.codec, |codec| {
            detect_ffmpeg_hw_encoder(Path::new(&ffmpeg), codec)
        })?;

        let draw_mouse = match env::var("PIULINK_DRAW_MOUSE").as_deref() {
            Ok("1") => "1",
            _ => "0",
        };
        let fps = req.fps.max(1);
        let auto_selected =
            preferred_enc.trim().is_empty() || preferred_enc.trim().eq_ignore_ascii_case("auto");

        let build_cmd = |selected_encoder: &str| {
            let mut cmd = Command::new(&ffmpeg);
            cmd.process_group(0).envs(&live_env);
            cmd.args(["-loglevel", "error", "-fflags", "nobuffer", "-flags", "low_delay"]);

            if selected_encoder.ends_with("_vaapi") {
                if let Some(vaapi_dev) = find_vaapi_render_device() {
                    cmd.args(["-vaapi_device", &vaapi_dev]);
                }
            }

            if use_testsrc {
                cmd.args([
                    "-re",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("testsrc2=size={}x{}:rate={fps}", req.width, req.height),
                ]);
            } else {
                let mut input_spec = display.clone();
                if let Some([x, y, w, h, _, _]) = x11_region() {
                    cmd.args(["-video_size", &format!("{w}x{h}")]);
                    input_spec = format!("{display}+{x},{y}");
                } else if let Some(disp_id) =
                    req.display_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                {
                    if let Ok(out) = Command::new("xrandr")
                        .env("DISPLAY", &display)
                        .arg("--query")
                        .output()
                    {
                        if out.status.success() {
                            let text = String::from_utf8_lossy(&out.stdout);
                            for line in text.lines() {
                                if let Some(rest) = line
                                    .strip_prefix(disp_id)
                                    .filter(|r| r.starts_with(" connected"))
                                {
                                    for tok in rest.split_whitespace() {
                                        if let Some((wh, off)) = tok.split_once('+') {
                                            if let (Some((w, h)), Some((ox, oy))) =
                                                (wh.split_once('x'), off.split_once('+'))
                                            {
                                                if w.parse::<u32>().is_ok()
                                                    && h.parse::<u32>().is_ok()
                                                    && ox.parse::<i32>().is_ok()
                                                    && oy.parse::<i32>().is_ok()
                                                {
                                                    cmd.args(["-video_size", &format!("{w}x{h}")]);
                                                    input_spec = format!("{display}+{ox},{oy}");
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                    break;
                                }
                            }
                        }
                    }
                }
                cmd.args([
                    "-f",
                    "x11grab",
                    "-draw_mouse",
                    draw_mouse,
                    "-framerate",
                    &fps.to_string(),
                    "-i",
                    &input_spec,
                ]);
            }

            let scale_vf = format!(
                "scale={0}:{1}:force_original_aspect_ratio=decrease:force_divisible_by=2,pad={0}:{1}:(ow-iw)/2:(oh-ih)/2",
                req.width, req.height
            );
            if selected_encoder.ends_with("_vaapi") {
                cmd.args(["-vf", &format!("{scale_vf},format=nv12,hwupload")]);
            } else {
                cmd.args(["-vf", &scale_vf, "-pix_fmt", "yuv420p"]);
            }

            cmd.args(build_ffmpeg_encoder_args(
                selected_encoder,
                req.codec,
                req.bitrate_kbps,
                fps,
            ));
            cmd.args(["-flush_packets", "1", "-max_delay", "0", "-f", muxer, "pipe:1"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit());
            cmd
        };

        let mut child = build_cmd(&encoder)
            .spawn()
            .with_context(|| format!("failed to spawn Linux capture/encoder ({ffmpeg})"))?;

        // Runtime hardware-encoder fallback: if a 256x256 probe succeeded but opening the
        // full-resolution stream fails immediately (e.g. NVENC session limit / unsupported
        // resolution), fall back once to software encoding so streaming still starts.
        if auto_selected && is_hw_ffmpeg_encoder(&encoder) {
            std::thread::sleep(Duration::from_millis(120));
            if let Ok(Some(status)) = child.try_wait() {
                if !status.success() {
                    let fallback = software_fallback_encoder(req.codec);
                    eprintln!(
                        "[piulink-linux] hardware encoder '{encoder}' exited early ({status}) at {}x{}@{}fps; falling back to software encoder '{fallback}'",
                        req.width, req.height, fps
                    );
                    child = build_cmd(fallback).spawn().with_context(|| {
                        format!(
                            "failed to spawn Linux software fallback encoder '{fallback}' ({ffmpeg})"
                        )
                    })?;
                }
            }
        }
        Ok(child)
    }

}

impl HostPlatformBackend for LinuxHostBackend {
    fn os_name(&self) -> &'static str {
        "linux"
    }

    fn enumerate_displays(&self) -> Vec<DisplayInfo> {
        let live_env = sync_graphical_env();
        let display_env = env::var("DISPLAY")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| live_env.get("DISPLAY").cloned())
            .unwrap_or_else(|| ":0".into());
        let mut xr_cmd = Command::new("xrandr");
        xr_cmd.env("DISPLAY", &display_env).arg("--query");
        if let Some(xauth) = live_env.get("XAUTHORITY") {
            xr_cmd.env("XAUTHORITY", xauth);
        }
        if let Ok(out) = xr_cmd.output()
        {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                let mut list = Vec::new();
                for line in text.lines() {
                    if let Some((name, rest)) = line.split_once(" connected") {
                        let mut width = 1920u32;
                        let mut height = 1080u32;
                        for tok in rest.split_whitespace() {
                            if let Some((wh, _)) = tok.split_once('+') {
                                if let Some((w, h)) = wh.split_once('x') {
                                    if let (Ok(pw), Ok(ph)) = (w.parse(), h.parse()) {
                                        width = pw;
                                        height = ph;
                                        break;
                                    }
                                }
                            }
                        }
                        list.push(DisplayInfo {
                            id: name.trim().to_owned(),
                            name: name.trim().to_owned(),
                            width,
                            height,
                            refresh_hz: 60,
                        });
                    }
                }
                if !list.is_empty() {
                    return list;
                }
            }
        }
        let drm = enumerate_drm_displays();
        if !drm.is_empty() {
            return drm;
        }
        vec![DisplayInfo {
            id: display_env,
            name: "Linux X11/Wayland Display".into(),
            width: 1920,
            height: 1080,
            refresh_hz: 60,
        }]
    }

    fn media_helper(&self) -> String {
        resolve_media_helper()
    }

    fn spawn_ffmpeg_annexb(&self, req: &VideoCaptureRequest) -> Result<Child> {
        self.spawn_video_process(req, None)
    }

    fn spawn_live_video(&self, req: &VideoCaptureRequest, live: &mut Option<super::linux_gst::Encoder>) -> Result<Child> {
        self.spawn_video_process(req, Some(live))
    }

    fn open_input_sink(&self, video: [u32; 2]) -> Box<dyn InputSink> {
        let live_env = sync_graphical_env();
        let wayland = is_wayland_session();
        if wayland {
            let locked = super::linux_unlock::is_screen_locked();
            if locked {
                if let Some(uinput) = UinputSink::try_open() {
                    return Box::new(uinput);
                }
            }
            if let Ok(guard) = ACTIVE_WAYLAND_PORTAL.lock() {
                if let Some(session) = guard.as_ref() {
                    let has_rd = session
                        .lock()
                        .map(|s| s.has_remote_desktop)
                        .unwrap_or(false);
                    if has_rd {
                        eprintln!("[piulink-linux] 已启用 Wayland RemoteDesktop Portal 输入注入");
                        return Box::new(WaylandPortalInput::new(Arc::clone(session), video));
                    }
                }
            }
            if let Some(uinput) = UinputSink::try_open() {
                return Box::new(uinput);
            }
        }
        let display = env::var("DISPLAY")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| live_env.get("DISPLAY").cloned())
            .unwrap_or_else(|| ":0".into());
        if let Some(direct) = DirectXTestInput::try_open(&display, video, wayland) {
            return Box::new(direct);
        }
        if let Some(uinput) = UinputSink::try_open() {
            return Box::new(uinput);
        }
        Box::new(LinuxXdotoolInput::new(display, video))
    }

    fn is_screen_locked(&self) -> bool {
        let _ = sync_graphical_env();
        super::linux_unlock::is_screen_locked()
    }

    fn trigger_auto_unlock(&self, credential: zeroize::Zeroizing<String>) -> &'static str {
        let _ = sync_graphical_env();
        super::linux_unlock::trigger(credential)
    }

    fn wake_mac(&self, local_ip: std::net::IpAddr) -> Option<String> {
        if local_ip.is_loopback() || local_ip.is_unspecified() {
            return None;
        }
        let target = local_ip.to_string();
        let out = Command::new("ip")
            .args(["-o", "addr", "show"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let mut parts = line.split_whitespace();
            let _idx = parts.next()?;
            let iface = parts.next()?;
            if iface == "lo" {
                continue;
            }
            if parts.any(|tok| tok.split('/').next() == Some(target.as_str())) {
                let path = format!("/sys/class/net/{iface}/address");
                if let Ok(raw) = std::fs::read_to_string(path) {
                    if let Some(mac) = super::parse_valid_unicast_mac(&raw) {
                        return Some(mac);
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_drm_mode_lines() {
        assert_eq!(parse_drm_mode("2560x1440\n"), Some((2560, 1440)));
        assert_eq!(parse_drm_mode("1920x1080i"), Some((1920, 1080)));
        assert_eq!(parse_drm_mode("invalid"), None);
    }

    #[test]
    fn maps_absolute_pointer_coordinates_with_letterboxing() {
        // 1920x1080 desktop inside 1920x1080 video (scale = 1.0)
        assert_eq!(map_abs_axis(960, 1920, 1920, 1920, 1.0), 960);
        assert_eq!(map_abs_axis(0, 1920, 1920, 1920, 1.0), 0);
        assert_eq!(map_abs_axis(1920, 1920, 1920, 1920, 1.0), 1919);
    }

    #[test]
    fn gstreamer_args_use_half_second_gop_on_software_and_vaapi_encoders() {
        for (fps, expected_gop) in [(24, 15), (30, 15), (60, 30), (120, 60)] {
            for (codec, enc, expected_elem) in [
                (VideoCodec::H264, "", "x264enc"),
                (VideoCodec::H264, "h264_vaapi", "vah264enc"),
                (VideoCodec::Hevc, "", "x265enc"),
                (VideoCodec::Hevc, "hevc_vaapi", "vah265enc"),
            ] {
                let args = build_gstreamer_args(
                    &VideoCaptureRequest {
                        width: 1920,
                        height: 1080,
                        fps,
                        bitrate_kbps: 10_000,
                        codec,
                        display_id: None,
                    },
                    true,
                    false,
                    enc,
                );
                assert!(args.iter().any(|a| a == expected_elem), "args={args:?}");
                let expected_key_int = format!("key-int-max={expected_gop}");
                assert!(
                    args.iter().any(|a| a == &expected_key_int),
                    "missing {expected_key_int} in {args:?}"
                );
            }
        }
    }

    #[test]
    fn nvenc_false_positive_falls_back_to_vaapi_then_software() {
        let encoders = " V..... h264_nvenc \n V..... h264_vaapi \n V..... hevc_nvenc \n V..... hevc_vaapi \n";
        // Simulate GT 1030 (/dev/nvidia0 exists, but NVENC session open fails) with working VA-API
        let chosen = select_hw_encoder_with_probe(
            VideoCodec::H264,
            encoders,
            true,
            Some("/dev/dri/renderD128"),
            |cand, _| cand == "h264_vaapi",
        );
        assert_eq!(chosen, "h264_vaapi");

        // When both NVENC and VA-API fail to probe, cleanly fall back to libx264 / libx265
        let sw_h264 = select_hw_encoder_with_probe(
            VideoCodec::H264,
            encoders,
            true,
            Some("/dev/dri/renderD128"),
            |_, _| false,
        );
        assert_eq!(sw_h264, "libx264");

        let sw_hevc = select_hw_encoder_with_probe(
            VideoCodec::Hevc,
            encoders,
            true,
            None,
            |_, _| false,
        );
        assert_eq!(sw_hevc, "libx265");
    }

    #[test]
    fn explicit_libx264_rejects_hevc_and_never_emits_nvenc_or_hevc_metadata_args() {
        assert!(resolve_ffmpeg_encoder_choice("libx264", VideoCodec::Hevc, |_| unreachable!()).is_err());
        let (enc, muxer) =
            resolve_ffmpeg_encoder_choice(" libx264 ", VideoCodec::H264, |_| unreachable!())
                .expect("libx264 for H264");
        assert_eq!(enc, "libx264");
        assert_eq!(muxer, "h264");

        let args = build_ffmpeg_encoder_args(&enc, VideoCodec::H264, 10_000, 60);
        assert!(args.windows(2).any(|w| w == ["-preset", "ultrafast"]));
        assert!(args.windows(2).any(|w| w == ["-tune", "zerolatency"]));
        assert!(!args.iter().any(|a| a == "p2" || a == "ull"));
        assert!(args.iter().any(|a| a == "h264_metadata=aud=insert"));
        assert!(!args.iter().any(|a| a == "hevc_metadata=aud=insert"));
    }

    #[test]
    fn vaapi_uses_vbr_native_aud_and_omits_metadata_bsf() {
        for (enc, codec) in [
            ("h264_vaapi", VideoCodec::H264),
            ("hevc_vaapi", VideoCodec::Hevc),
        ] {
            let args = build_ffmpeg_encoder_args(enc, codec, 12_000, 60);
            assert!(args.windows(2).any(|w| w == ["-rc_mode", "VBR"]), "{args:?}");
            assert!(args.windows(2).any(|w| w == ["-aud", "1"]), "{args:?}");
            assert!(!args.iter().any(|a| a == "-bsf:v"), "{args:?}");
            assert!(!args.iter().any(|a| a.contains("_metadata")), "{args:?}");
        }
    }

    #[test]
    fn software_alias_resolves_per_codec() {
        let (h264, m1) =
            resolve_ffmpeg_encoder_choice("software", VideoCodec::H264, |_| unreachable!())
                .unwrap();
        assert_eq!((h264.as_str(), m1), ("libx264", "h264"));
        let (hevc, m2) =
            resolve_ffmpeg_encoder_choice("cpu", VideoCodec::Hevc, |_| unreachable!()).unwrap();
        assert_eq!((hevc.as_str(), m2), ("libx265", "hevc"));
    }

    #[test]
    fn gstreamer_pipewire_args_include_fd_node_keepalive_and_correct_format() {
        let req = VideoCaptureRequest {
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_kbps: 12_000,
            codec: VideoCodec::H264,
            display_id: None,
        };
        let va_args = build_gstreamer_pipewire_args(&req, 7, 42, "vah264enc").unwrap();
        assert!(va_args.iter().any(|a| a == "pipewiresrc"), "{va_args:?}");
        assert!(va_args.iter().any(|a| a == "fd=7"), "{va_args:?}");
        assert!(va_args.iter().any(|a| a == "path=42"), "{va_args:?}");
        assert!(va_args.iter().any(|a| a == "keepalive-time=1000"), "{va_args:?}");
        assert!(
            va_args.iter().any(|a| a.contains("format=NV12")),
            "{va_args:?}"
        );
        assert!(va_args.iter().any(|a| a == "vah264enc"), "{va_args:?}");

        let sw_args = build_gstreamer_pipewire_args(&req, 9, 99, "x264enc").unwrap();
        assert!(sw_args.iter().any(|a| a == "fd=9"), "{sw_args:?}");
        assert!(sw_args.iter().any(|a| a == "path=99"), "{sw_args:?}");
        assert!(
            sw_args.iter().any(|a| a.contains("format=I420")),
            "{sw_args:?}"
        );
        assert!(sw_args.iter().any(|a| a == "x264enc"), "{sw_args:?}");
    }

    #[test]
    fn evdev_keycode_and_button_mapping_cover_standard_inputs() {
        assert_eq!(vk_to_evdev_keycode(0x1B), Some(1)); // ESC
        assert_eq!(vk_to_evdev_keycode(0x0D), Some(28)); // ENTER
        assert_eq!(vk_to_evdev_keycode(0x41), Some(30)); // A
        assert_eq!(vk_to_evdev_keycode(0x20), Some(57)); // SPACE
        assert_eq!(vk_to_evdev_keycode(0x70), Some(59)); // F1
        assert_eq!(button_to_evdev(1), 0x110); // BTN_LEFT
        assert_eq!(button_to_evdev(2), 0x112); // BTN_MIDDLE
        assert_eq!(button_to_evdev(3), 0x111); // BTN_RIGHT
    }

    #[test]
    fn portal_block_reason_produces_chinese_diagnostic_and_slate_subtitle() {
        let locked = PortalBlockReason::ScreenLocked("会话 2 已锁屏".into());
        assert!(locked.chinese_log().contains("Wayland 录屏受阻"));
        assert!(locked.slate_zh().0.contains("已锁定"));
        assert!(locked.slate_zh().1.contains("解锁"));
        assert!(locked.slate_en().1.contains("Locked"));
        assert!(PortalBlockReason::Inhibited.chinese_log().contains("gdm-greeter"));
        assert!(PortalBlockReason::ApprovalTimeout.chinese_log().contains("授权超时"));
        assert!(PortalBlockReason::ApprovalTimeout.slate_zh().1.contains("允许"));
        assert_eq!(escape_drawtext_value("测试:100%'a\\b"), "测试\\:100\\%\\'a\\\\b");
    }

    #[test]
    fn hw_encoder_classifier_and_software_fallback_match_codecs() {
        assert!(is_hw_ffmpeg_encoder("h264_nvenc"));
        assert!(is_hw_ffmpeg_encoder("hevc_vaapi"));
        assert!(is_hw_ffmpeg_encoder("h264_qsv"));
        assert!(!is_hw_ffmpeg_encoder("libx264"));
        assert!(!is_hw_ffmpeg_encoder("libx265"));
        assert_eq!(software_fallback_encoder(VideoCodec::H264), "libx264");
        assert_eq!(software_fallback_encoder(VideoCodec::Hevc), "libx265");
    }

    #[test]
    fn all_gstreamer_encoders_enable_aud_and_zero_bframes() {
        for (codec, enc, expected_aud_prop) in [
            (VideoCodec::H264, "x264enc", "aud=true"),
            (VideoCodec::H264, "vah264enc", "aud=true"),
            (VideoCodec::H264, "nvh264enc", "aud=true"),
            (
                VideoCodec::Hevc,
                "x265enc",
                "option-string=aud=1:bframes=0:repeat-headers=1",
            ),
            (VideoCodec::Hevc, "vah265enc", "aud=true"),
            (VideoCodec::Hevc, "nvh265enc", "aud=true"),
        ] {
            let req = VideoCaptureRequest {
                width: 1920,
                height: 1080,
                fps: 60,
                bitrate_kbps: 10_000,
                codec,
                display_id: None,
            };
            let pw_args = build_gstreamer_pipewire_args(&req, 5, 11, enc).unwrap();
            assert!(
                pw_args.iter().any(|a| a == expected_aud_prop),
                "PipeWire args for {enc} missing {expected_aud_prop}: {pw_args:?}"
            );
            let x11_args = build_gstreamer_args(&req, true, false, enc);
            assert!(
                x11_args.iter().any(|a| a == expected_aud_prop),
                "GStreamer args for {enc} missing {expected_aud_prop}: {x11_args:?}"
            );
        }
    }

    #[test]
    fn parses_systemd_user_environment_and_discovers_wayland_socket() {
        let sample = "\
PATH=/usr/bin:/bin\n\
WAYLAND_DISPLAY=wayland-0\n\
XDG_SESSION_TYPE=wayland\n\
XDG_CURRENT_DESKTOP=\"ubuntu:GNOME\"\n\
DISPLAY=:0\n\
XAUTHORITY='/run/user/1000/.mutter-Xwaylandauth.YNL603'\n\
UNRELATED_KEY=ignored\n";
        let parsed = parse_systemd_environment_lines(sample);
        assert_eq!(parsed.get("WAYLAND_DISPLAY").map(String::as_str), Some("wayland-0"));
        assert_eq!(parsed.get("XDG_SESSION_TYPE").map(String::as_str), Some("wayland"));
        assert_eq!(
            parsed.get("XDG_CURRENT_DESKTOP").map(String::as_str),
            Some("ubuntu:GNOME")
        );
        assert_eq!(parsed.get("DISPLAY").map(String::as_str), Some(":0"));
        assert_eq!(
            parsed.get("XAUTHORITY").map(String::as_str),
            Some("/run/user/1000/.mutter-Xwaylandauth.YNL603")
        );
        assert!(!parsed.contains_key("UNRELATED_KEY"));

        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("wayland-0.lock"), b"").unwrap();
        assert!(discover_wayland_socket_in_dir(tmp.path()).is_none());
        std::fs::write(tmp.path().join("wayland-1"), b"").unwrap();
        assert_eq!(
            discover_wayland_socket_in_dir(tmp.path()).as_deref(),
            Some("wayland-1")
        );
        std::fs::write(tmp.path().join("wayland-0"), b"").unwrap();
        assert_eq!(
            discover_wayland_socket_in_dir(tmp.path()).as_deref(),
            Some("wayland-0")
        );
    }
}
