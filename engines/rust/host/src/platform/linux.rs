use std::{
    env,
    ffi::{c_char, c_int, c_uint, c_ulong, c_void, CString},
    fs,
    io::Write,
    mem::transmute,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    ptr::null,
    sync::OnceLock,
};

use anyhow::{Context, Result};

use super::{DisplayInfo, HostPlatformBackend, InputSink, VideoCaptureRequest, VideoCodec};

#[derive(Default)]
pub struct LinuxHostBackend;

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
    XTestFakeRelativeMotionEvent: unsafe extern "C" fn(*mut c_void, c_int, c_int, c_ulong) -> c_int,
    XTestFakeMotionEvent: unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int, c_ulong) -> c_int,
    XTestFakeButtonEvent: unsafe extern "C" fn(*mut c_void, c_uint, c_int, c_ulong) -> c_int,
    XTestFakeKeyEvent: unsafe extern "C" fn(*mut c_void, c_uint, c_int, c_ulong) -> c_int,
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
struct DirectXTestInput {
    lib: &'static LibX11Test,
    display: *mut c_void,
    screen: c_int,
    desktop: [u32; 2],
    video: [u32; 2],
}

// `DirectXTestInput` owns its private `Display*` connection and is only accessed via `&mut self`.
unsafe impl Send for DirectXTestInput {}

impl DirectXTestInput {
    fn try_open(display_name: &str, video: [u32; 2]) -> Option<Self> {
        let lib = libx11_test()?;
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
        })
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

impl InputSink for DirectXTestInput {
    fn mouse_move_rel(&mut self, dx: i16, dy: i16) {
        unsafe {
            (self.lib.XTestFakeRelativeMotionEvent)(
                self.display,
                c_int::from(dx),
                c_int::from(dy),
                0,
            );
            (self.lib.XFlush)(self.display);
        }
    }

    fn mouse_move_abs(&mut self, x: i16, y: i16, ref_w: i16, ref_h: i16) {
        if ref_w <= 0 || ref_h <= 0 {
            return;
        }
        let scale = (f64::from(self.video[0]) / f64::from(self.desktop[0]))
            .min(f64::from(self.video[1]) / f64::from(self.desktop[1]));
        let abs_x = map_abs_axis(x, ref_w, self.desktop[0], self.video[0], scale) as c_int;
        let abs_y = map_abs_axis(y, ref_h, self.desktop[1], self.video[1], scale) as c_int;
        unsafe {
            (self.lib.XTestFakeMotionEvent)(self.display, self.screen, abs_x, abs_y, 0);
            (self.lib.XFlush)(self.display);
        }
    }

    fn mouse_button(&mut self, down: bool, button: u8) {
        let xbtn: c_uint = match button {
            1 => 1,
            2 => 2,
            3 => 3,
            4 => 8,
            5 => 9,
            _ => 1,
        };
        unsafe {
            (self.lib.XTestFakeButtonEvent)(self.display, xbtn, c_int::from(down), 0);
            (self.lib.XFlush)(self.display);
        }
    }

    fn mouse_scroll(&mut self, clicks: i16) {
        if clicks == 0 {
            return;
        }
        let clamped = clicks.clamp(-64, 64);
        let xbtn: c_uint = if clamped > 0 { 4 } else { 5 };
        for _ in 0..clamped.unsigned_abs() {
            unsafe {
                (self.lib.XTestFakeButtonEvent)(self.display, xbtn, 1, 0);
                (self.lib.XTestFakeButtonEvent)(self.display, xbtn, 0, 0);
            }
        }
        unsafe {
            (self.lib.XFlush)(self.display);
        }
    }

    fn key_event(&mut self, vk_code: u16, down: bool) {
        let Some(keysym_name) = super::linux_keysym::vk_to_x11_keysym(vk_code) else {
            return;
        };
        let Ok(name_c) = CString::new(keysym_name) else {
            return;
        };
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
        let scale = (f64::from(self.video[0]) / f64::from(desktop[0]))
            .min(f64::from(self.video[1]) / f64::from(desktop[1]));
        let xs = map_abs_axis(x, ref_w, desktop[0], self.video[0], scale).to_string();
        let ys = map_abs_axis(y, ref_h, desktop[1], self.video[1], scale).to_string();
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
        .stderr(Stdio::null());
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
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
    let gop = (fps.max(1) / 2).max(15);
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
                "-x264-params",
                "repeat-headers=1:scenecut=0",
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
        h264: String,
        hevc: String,
        vaapi: Option<String>,
        nvidia: bool,
        probed_at: std::time::Instant,
    }
    static DETECTED: Mutex<Option<CachedEncoders>> = Mutex::new(None);
    let current_vaapi = find_vaapi_render_device();
    let has_nvidia = Path::new("/dev/nvidia0").exists();
    let has_hw_device = has_nvidia || current_vaapi.is_some();
    if let Ok(guard) = DETECTED.lock() {
        if let Some(cached) = guard.as_ref() {
            let sw_only = cached.h264 == "libx264" && cached.hevc == "libx265";
            let expired =
                has_hw_device && sw_only && cached.probed_at.elapsed() >= HW_PROBE_FAILURE_TTL;
            if !expired && cached.vaapi == current_vaapi && cached.nvidia == has_nvidia {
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
                    format!("bitrate={bitrate}"),
                    format!("gop-size={gop}"),
                ]);
            } else if preferred_enc.contains("vaapi") || preferred_enc == "vah265enc" {
                args.extend([
                    "vah265enc".into(),
                    format!("bitrate={bitrate}"),
                    "rate-control=cbr".into(),
                    format!("key-int-max={gop}"),
                ]);
            } else {
                args.extend([
                    "x265enc".into(),
                    "tune=zerolatency".into(),
                    "speed-preset=ultrafast".into(),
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
                    format!("bitrate={bitrate}"),
                    format!("gop-size={gop}"),
                ]);
            } else if preferred_enc.contains("vaapi") || preferred_enc == "vah264enc" {
                args.extend([
                    "vah264enc".into(),
                    format!("bitrate={bitrate}"),
                    "rate-control=cbr".into(),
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

impl HostPlatformBackend for LinuxHostBackend {
    fn os_name(&self) -> &'static str {
        "linux"
    }

    fn enumerate_displays(&self) -> Vec<DisplayInfo> {
        let display_env = env::var("DISPLAY").unwrap_or_else(|_| ":0".into());
        if let Ok(out) = Command::new("xrandr")
            .env("DISPLAY", &display_env)
            .arg("--query")
            .output()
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
        let explicit_ffmpeg = env::var("PIULINK_FFMPEG")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let display = env::var("DISPLAY").unwrap_or_else(|_| ":0.0".into());
        let preferred_enc = env::var("PIULINK_ENCODER").unwrap_or_default();
        let capture_source = env::var("PIULINK_CAPTURE_SOURCE").unwrap_or_default();
        let use_pipewire = capture_source.eq_ignore_ascii_case("pipewire");
        let use_testsrc = capture_source.eq_ignore_ascii_case("testsrc")
            || (!use_pipewire
                && !capture_source.eq_ignore_ascii_case("x11grab")
                && env::var("DISPLAY").is_err()
                && !can_open_x11_display(&display));
        let draw_mouse_bool = matches!(env::var("PIULINK_DRAW_MOUSE").as_deref(), Ok("1"));

        if (use_pipewire || (explicit_ffmpeg.is_none() && find_in_path("ffmpeg").is_none()))
            && find_in_path("gst-launch-1.0").is_some()
        {
            if let Some(gst) = find_in_path("gst-launch-1.0") {
                let args = build_gstreamer_args(req, use_testsrc, draw_mouse_bool, &preferred_enc);
                let mut cmd = Command::new(&gst);
                cmd.args(&args)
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
        let mut cmd = Command::new(&ffmpeg);
        cmd.args(["-loglevel", "error", "-fflags", "nobuffer", "-flags", "low_delay"]);

        if encoder.ends_with("_vaapi") {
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
            if let Some(disp_id) = req.display_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if let Ok(out) = Command::new("xrandr")
                    .env("DISPLAY", &display)
                    .arg("--query")
                    .output()
                {
                    if out.status.success() {
                        let text = String::from_utf8_lossy(&out.stdout);
                        for line in text.lines() {
                            if let Some(rest) = line.strip_prefix(disp_id).filter(|r| r.starts_with(" connected")) {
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
        if encoder.ends_with("_vaapi") {
            cmd.args([
                "-vf",
                &format!("{scale_vf},format=nv12,hwupload"),
            ]);
        } else {
            cmd.args(["-vf", &scale_vf, "-pix_fmt", "yuv420p"]);
        }

        cmd.args(build_ffmpeg_encoder_args(
            &encoder,
            req.codec,
            req.bitrate_kbps,
            fps,
        ));
        cmd.args(["-f", muxer, "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        cmd.spawn()
            .with_context(|| format!("failed to spawn Linux capture/encoder ({ffmpeg})"))
    }

    fn open_input_sink(&self, video: [u32; 2]) -> Box<dyn InputSink> {
        let display = env::var("DISPLAY").unwrap_or_else(|_| ":0".into());
        if let Some(direct) = DirectXTestInput::try_open(&display, video) {
            return Box::new(direct);
        }
        Box::new(LinuxXdotoolInput::new(display, video))
    }

    fn is_screen_locked(&self) -> bool {
        super::linux_unlock::is_screen_locked()
    }

    fn trigger_auto_unlock(&self, credential: zeroize::Zeroizing<String>) -> &'static str {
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
}
