//! Owner-managed virtual displays live only as long as their helper's stdin.

use serde::{Deserialize, Serialize};
use std::{
    io::{self, ErrorKind, Read, Write},
    os::fd::{AsRawFd, RawFd},
    path::{Path, PathBuf},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio},
    sync::{atomic::AtomicBool, Arc},
    thread,
    time::{Duration, Instant},
};

const CAPACITY: usize = 4;
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_TTL: Duration = Duration::from_secs(2);
const CREATE_TIMEOUT: Duration = Duration::from_secs(10);
const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(10);
const RESPONSE_LIMIT: usize = 64;
const STDERR_LIMIT: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Display {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

#[derive(Deserialize)]
struct Capability {
    available: bool,
    reason: Option<UnavailableReason>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum UnavailableReason {
    DesktopLocked,
    DesktopUnavailable,
    VirtualDisplayUnsupported,
}

impl UnavailableReason {
    fn code(self) -> &'static str {
        match self {
            Self::DesktopLocked => "desktop_locked",
            Self::DesktopUnavailable => "desktop_unavailable",
            Self::VirtualDisplayUnsupported => "virtual_display_unsupported",
        }
    }
}

type CommandResult<T> = Result<T, &'static str>;

pub(crate) struct VirtualDisplays {
    helper: Option<PathBuf>,
    capability: Option<(Instant, Option<&'static str>)>,
    displays: Vec<Owned>,
}

struct Owned {
    display: Display,
    helper: Helper,
    session: Option<Arc<AtomicBool>>,
    multi_mode: bool,
    hidpi: bool,
}

pub(crate) struct DetachedDisplay(#[allow(dead_code)] Owned);

impl VirtualDisplays {
    pub(crate) fn new(capture: &Path, enabled: bool) -> Self {
        Self {
            helper: enabled.then(|| capture.with_file_name("PiuLinkVirtualDisplay")),
            capability: None,
            displays: Vec::new(),
        }
    }

    pub(crate) fn available(&mut self) -> bool {
        self.unavailable_reason().is_none()
    }

    pub(crate) fn unavailable_reason(&mut self) -> Option<&'static str> {
        let Some(helper) = self.helper.as_ref() else {
            return Some("unsupported");
        };
        if let Some((cached, reason)) = self.capability {
            if cached.elapsed() < PROBE_TTL {
                return reason;
            }
        }
        let reason = match check(helper) {
            Ok(Capability { available: true, .. }) => None,
            Ok(Capability { reason: Some(reason), .. }) => Some(reason.code()),
            _ => Some("driver_unavailable"),
        };
        self.capability = Some((Instant::now(), reason));
        reason
    }

    pub(crate) fn displays(&mut self) -> Vec<Display> {
        self.reap();
        self.displays.iter().map(|entry| entry.display).collect()
    }

    fn reap(&mut self) {
        self.displays
            .retain_mut(|entry| matches!(entry.helper.child.try_wait(), Ok(None)));
    }

    pub(crate) fn contains(&mut self, id: u32) -> bool {
        self.reap();
        self.displays.iter().any(|entry| entry.display.id == id)
    }

    pub(crate) fn session_ids(&mut self, session: &Arc<AtomicBool>) -> Vec<u32> {
        self.reap();
        self.displays
            .iter()
            .filter(|entry| {
                entry
                    .session
                    .as_ref()
                    .is_some_and(|owner| Arc::ptr_eq(owner, session))
            })
            .map(|entry| entry.display.id)
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn session_supports_resize(&mut self, id: u32, session: &Arc<AtomicBool>) -> bool {
        self.reap();
        self.displays.iter().any(|entry| {
            entry.display.id == id
                && entry.multi_mode
                && entry
                    .session
                    .as_ref()
                    .is_some_and(|owner| Arc::ptr_eq(owner, session))
        })
    }

    pub(crate) fn supports_resize(&mut self, id: u32) -> bool {
        self.reap();
        self.displays
            .iter()
            .any(|entry| entry.display.id == id && entry.multi_mode)
    }

    pub(crate) fn display_state(&mut self, id: u32) -> Option<(Display, bool)> {
        self.reap();
        self.displays
            .iter()
            .find(|entry| entry.display.id == id)
            .map(|entry| (entry.display, entry.hidpi))
    }

    pub(crate) fn record_size(
        &mut self,
        id: u32,
        width: u32,
        height: u32,
        fps: Option<u32>,
    ) {
        if let Some(entry) = self.displays.iter_mut().find(|entry| entry.display.id == id) {
            entry.display.width = width;
            entry.display.height = height;
            if let Some(fps) = fps {
                entry.display.fps = fps;
            }
        }
    }

    /// Updates an active virtual display's mode in-place by sending a `RESIZE`
    /// command over the live `PiuLinkVirtualDisplay` helper stdin pipe (which
    /// invokes `CGVirtualDisplay::applySettings:` without recreating the display).
    pub(crate) fn resize_in_place(
        &mut self,
        id: u32,
        width: u32,
        height: u32,
        fps: u32,
        hidpi: bool,
    ) -> CommandResult<()> {
        self.reap();
        if !supported_dimensions(width, height) || !(24..=240).contains(&fps) {
            return Err("invalid_display_mode");
        }
        let entry = self
            .displays
            .iter_mut()
            .find(|entry| entry.display.id == id)
            .ok_or("virtual_display_not_found")?;
        let hidpi_flag = u32::from(hidpi);
        let cmd = format!("RESIZE {width} {height} {fps} {hidpi_flag}\n");
        let stdin = entry
            .helper
            .stdin
            .as_mut()
            .ok_or("virtual_display_failed")?;
        stdin
            .write_all(cmd.as_bytes())
            .and_then(|()| stdin.flush())
            .map_err(|_| "virtual_display_failed")?;
        let response = entry
            .helper
            .read_line(Instant::now() + CREATE_TIMEOUT)
            .map_err(|error| {
                let stderr = entry.helper.read_stderr();
                if stderr.is_empty() {
                    eprintln!("Virtual display resize failed ({id}): {error:#}");
                } else {
                    eprintln!("Virtual display resize failed ({id}): {error:#}; stderr: {stderr}");
                }
                "virtual_display_failed"
            })?;
        let text = std::str::from_utf8(&response).map_err(|_| "virtual_display_failed")?;
        let trimmed = text.trim();
        if let Some(error_body) = trimmed.strip_prefix("ERROR ") {
            eprintln!("Virtual display resize rejected ({id} -> {width}x{height}@{fps} hidpi={hidpi_flag}): {error_body}");
            if error_body.starts_with("resize_timeout") {
                return Err("resize_timeout");
            }
            return Err("display_mode_unavailable");
        }
        let Some(rest) = trimmed.strip_prefix("RESIZED ") else {
            return Err("display_mode_unavailable");
        };
        let mut parts = rest.split_whitespace();
        let actual_w: u32 = parts.next().and_then(|s| s.parse().ok()).ok_or("virtual_display_failed")?;
        let actual_h: u32 = parts.next().and_then(|s| s.parse().ok()).ok_or("virtual_display_failed")?;
        let actual_fps: u32 = parts.next().and_then(|s| s.parse().ok()).ok_or("virtual_display_failed")?;
        let actual_hidpi: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        if actual_w != width || actual_h != height || actual_fps != fps || actual_hidpi != hidpi_flag {
            return Err("display_mode_unavailable");
        }
        entry.display.width = actual_w;
        entry.display.height = actual_h;
        entry.display.fps = actual_fps;
        entry.hidpi = hidpi;
        Ok(())
    }

    pub(crate) fn creation_capability(
        &mut self,
        physical_capture: bool,
    ) -> (Option<usize>, &'static str) {
        self.reap();
        if let Some(reason) = self.unavailable_reason() {
            (None, reason)
        } else if !physical_capture {
            (None, "physical_capture_required")
        } else if self.displays.len() >= CAPACITY {
            (None, "limit_reached")
        } else {
            (Some(self.displays.len()), "available")
        }
    }

    pub(crate) fn create(&mut self, width: u32, height: u32, fps: u32) -> CommandResult<()> {
        self.create_owned(width, height, fps, None).map(|_| ())
    }

    pub(crate) fn create_session(
        &mut self,
        width: u32,
        height: u32,
        fps: u32,
        session: Arc<AtomicBool>,
    ) -> CommandResult<u32> {
        let (width, height) = if supported_dimensions(width, height) {
            (width, height)
        } else {
            (1920, 1080)
        };
        self.create_owned(width, height, fps.clamp(24, 240), Some(session))
    }

    fn create_owned(
        &mut self,
        width: u32,
        height: u32,
        fps: u32,
        session: Option<Arc<AtomicBool>>,
    ) -> CommandResult<u32> {
        if !supported_dimensions(width, height) || !(24..=240).contains(&fps) {
            return Err("invalid_display_mode");
        }
        let existing = self.displays();
        if existing.len() >= CAPACITY {
            return Err("virtual_display_limit");
        }
        if !self.available() {
            return Err("virtual_displays_unavailable");
        }
        let helper = self.helper.as_ref().expect("Available helper");
        let multi = match create(helper, "--create-multi", width, height, fps) {
            Ok(ready) => Some(ready),
            Err(error) => {
                eprintln!("Virtual display --create-multi failed (falling back to --create): {error:#}");
                None
            }
        };
        let multi_mode = multi.is_some();
        let (id, process) = match multi {
            Some(ready) => ready,
            None => create(helper, "--create", width, height, fps).map_err(|error| {
                eprintln!("Virtual display creation failed ({width}x{height}@{fps}): {error:#}");
                "virtual_display_failed"
            })?,
        };
        if existing.iter().any(|display| display.id == id) {
            return Err("virtual_display_failed");
        }
        self.displays.push(Owned {
            display: Display {
                id,
                width,
                height,
                fps,
            },
            helper: process,
            session,
            multi_mode,
            hidpi: false,
        });
        Ok(id)
    }

    pub(crate) fn remove(&mut self, id: u32) -> CommandResult<()> {
        let _ = self.take(id)?;
        Ok(())
    }

    pub(crate) fn take(&mut self, id: u32) -> CommandResult<DetachedDisplay> {
        self.reap();
        let index = self
            .displays
            .iter()
            .position(|entry| entry.display.id == id)
            .ok_or("virtual_display_not_found")?;
        Ok(DetachedDisplay(self.displays.remove(index)))
    }

    pub(crate) fn take_session(
        &mut self,
        id: u32,
        session: &Arc<AtomicBool>,
    ) -> CommandResult<DetachedDisplay> {
        self.reap();
        let index = self
            .displays
            .iter()
            .position(|entry| {
                entry.display.id == id
                    && entry
                        .session
                        .as_ref()
                        .is_some_and(|owner| Arc::ptr_eq(owner, session))
            })
            .ok_or("output_protected")?;
        Ok(DetachedDisplay(self.displays.remove(index)))
    }

    pub(crate) fn clear_session(&mut self, session: &Arc<AtomicBool>) {
        self.displays.retain(|entry| {
            entry
                .session
                .as_ref()
                .is_none_or(|owner| !Arc::ptr_eq(owner, session))
        });
    }

    pub(crate) fn clear(&mut self) {
        self.displays.clear();
    }
}

fn supported_dimensions(width: u32, height: u32) -> bool {
    width % 2 == 0
        && height % 2 == 0
        && (((320..=7680).contains(&width) && (240..=4320).contains(&height))
            || ((240..=4320).contains(&width) && (320..=7680).contains(&height)))
}

#[derive(Debug)]
struct Helper {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
}

impl Helper {
    fn launch(path: &Path, arguments: &[&str], hold: bool) -> io::Result<Self> {
        let mut child = Command::new(path)
            .args(arguments)
            .stdin(if hold { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        if let Some(ref out) = stdout {
            set_nonblocking(out.as_raw_fd())?;
        }
        if let Some(ref err) = stderr {
            set_nonblocking(err.as_raw_fd())?;
        }
        Ok(Self {
            child,
            stdin,
            stdout,
            stderr,
        })
    }

    fn read_stderr(&mut self) -> String {
        let Some(stderr) = self.stderr.as_mut() else {
            return String::new();
        };
        let mut buf = Vec::with_capacity(512);
        let mut chunk = [0u8; 256];
        let deadline = Instant::now() + Duration::from_millis(100);
        loop {
            match stderr.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let remaining = STDERR_LIMIT.saturating_sub(buf.len());
                    buf.extend_from_slice(&chunk[..n.min(remaining)]);
                    if buf.len() >= STDERR_LIMIT {
                        break;
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    if !buf.is_empty() || Instant::now() >= deadline {
                        break;
                    }
                    if matches!(self.child.try_wait(), Ok(Some(_))) {
                        thread::sleep(POLL);
                        if let Ok(n) = stderr.read(&mut chunk) {
                            let remaining = STDERR_LIMIT.saturating_sub(buf.len());
                            buf.extend_from_slice(&chunk[..n.min(remaining)]);
                        }
                        break;
                    }
                    thread::sleep(POLL);
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&buf).trim().to_string()
    }

    fn error_with_stderr(&mut self, kind: ErrorKind, context: &str) -> io::Error {
        let stderr = self.read_stderr();
        if stderr.is_empty() {
            if let Ok(Some(status)) = self.child.try_wait() {
                return io::Error::new(kind, format!("{context} (exit status: {status})"));
            }
            return io::Error::new(kind, context.to_string());
        }
        io::Error::new(kind, format!("{context}; stderr: {stderr}"))
    }

    fn read_line(&mut self, deadline: Instant) -> io::Result<Vec<u8>> {
        self.read(deadline, true)
    }

    fn read(&mut self, deadline: Instant, stop_at_line: bool) -> io::Result<Vec<u8>> {
        let stdout = self.stdout.as_mut().ok_or(ErrorKind::BrokenPipe)?;
        let mut output = Vec::with_capacity(RESPONSE_LIMIT);
        let mut byte = [0u8; 1];
        loop {
            if Instant::now() >= deadline {
                return Err(ErrorKind::TimedOut.into());
            }
            match stdout.read(&mut byte) {
                Ok(0) => return Ok(output),
                Ok(_) => {
                    output.push(byte[0]);
                    if output.len() > RESPONSE_LIMIT {
                        return Err(ErrorKind::InvalidData.into());
                    }
                    if stop_at_line && byte[0] == b'\n' {
                        return Ok(output);
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => thread::sleep(POLL),
                Err(error) if error.kind() == ErrorKind::Interrupted => (),
                Err(error) => return Err(error),
            }
        }
    }

    fn wait_success(&mut self, deadline: Instant) -> io::Result<()> {
        loop {
            match self.child.try_wait()? {
                Some(status) if status.success() => return Ok(()),
                Some(status) => {
                    let stderr = self.read_stderr();
                    if stderr.is_empty() {
                        return Err(io::Error::other(format!(
                            "virtual display helper failed (exit status: {status})"
                        )));
                    }
                    return Err(io::Error::other(format!(
                        "virtual display helper failed (exit status: {status}); stderr: {stderr}"
                    )));
                }
                None if Instant::now() >= deadline => return Err(ErrorKind::TimedOut.into()),
                None => thread::sleep(POLL),
            }
        }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.stdin.take();
        let deadline = Instant::now() + SHUTDOWN_GRACE;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
                _ => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn check(path: &Path) -> io::Result<Capability> {
    let mut helper = Helper::launch(path, &["--check"], false)?;
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let output = helper.read(deadline, false)?;
    helper.wait_success(deadline)?;
    Ok(serde_json::from_slice(&output)?)
}

fn create(
    path: &Path,
    action: &str,
    width: u32,
    height: u32,
    fps: u32,
) -> io::Result<(u32, Helper)> {
    let mut helper = Helper::launch(
        path,
        &[
            action,
            &width.to_string(),
            &height.to_string(),
            &fps.to_string(),
        ],
        true,
    )?;
    let output = match helper.read(Instant::now() + CREATE_TIMEOUT, true) {
        Ok(output) => output,
        Err(error) => {
            let stderr = helper.read_stderr();
            if stderr.is_empty() {
                return Err(error);
            }
            return Err(io::Error::new(
                error.kind(),
                format!("{error}; stderr: {stderr}"),
            ));
        }
    };
    let id = match std::str::from_utf8(&output)
        .ok()
        .and_then(|line| line.strip_prefix("READY ")?.strip_suffix('\n'))
        .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|id| id.parse::<u32>().ok())
        .filter(|id| *id != 0)
    {
        Some(id) => id,
        None => {
            let context = if output.is_empty() {
                "helper exited without READY"
            } else {
                "invalid helper READY output"
            };
            return Err(helper.error_with_stderr(ErrorKind::InvalidData, context));
        }
    };
    let extra_status = if let Some(stdout) = helper.stdout.as_mut() {
        let mut extra = [0u8; 1];
        loop {
            match stdout.read(&mut extra) {
                Ok(0) => break Err((ErrorKind::BrokenPipe, "helper closed stdout after READY")),
                Ok(_) => break Err((ErrorKind::InvalidData, "unexpected trailing helper output")),
                Err(error) if error.kind() == ErrorKind::WouldBlock => break Ok(()),
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
    } else {
        Ok(())
    };
    if let Err((kind, context)) = extra_status {
        return Err(helper.error_with_stderr(kind, context));
    }
    if helper.child.try_wait()?.is_some() {
        return Err(helper.error_with_stderr(ErrorKind::BrokenPipe, "helper exited after READY"));
    }
    Ok((id, helper))
}

fn set_nonblocking(fd: RawFd) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt, sync::Mutex};

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn reports_locked_or_unavailable_preview_without_enabling_creation() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = tempfile::tempdir().unwrap();
        let helper = root.path().join("PiuLinkVirtualDisplay");
        for (json, expected) in [
            (r#"{"available":false,"reason":"desktop_locked"}"#, "desktop_locked"),
            (r#"{"available":false,"reason":"desktop_unavailable"}"#, "desktop_unavailable"),
            (r#"{"available":false,"reason":"virtual_display_unsupported"}"#, "virtual_display_unsupported"),
            (r#"{"available":false}"#, "driver_unavailable"),
        ] {
            fs::write(&helper, format!("#!/bin/sh\nprintf '%s\\n' '{json}'\n")).unwrap();
            fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
            let mut displays = VirtualDisplays::new(&root.path().join("PiuLinkCapture"), true);
            assert_eq!(displays.creation_capability(true), (None, expected));
            assert_eq!(displays.create(1920, 1080, 60), Err("virtual_displays_unavailable"));
        }
    }

    pub(crate) fn fixture(root: &Path, enabled: bool) -> VirtualDisplays {
        let helper = root.join("PiuLinkVirtualDisplay");
        fs::write(
            &helper,
            concat!(
                "#!/bin/sh\n",
                "case \"$1\" in\n",
                "--check) printf '%s\\n' '{\"available\":true}';;\n",
                "--create) printf 'READY %s\\n' \"$2\"; IFS= read -r ignored; ",
                "printf 'released' > \"${0%/*}/released-$2\";;\n",
                "*) exit 1;;\nesac\n",
            ),
        )
        .unwrap();
        fs::set_permissions(helper, fs::Permissions::from_mode(0o700)).unwrap();
        VirtualDisplays::new(&root.join("PiuLinkCapture"), enabled)
    }

    #[test]
    fn lifecycle_is_local_opt_in_bounded_and_releases_only_owned_displays() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = tempfile::tempdir().unwrap();
        let mut disabled = fixture(root.path(), false);
        assert!(!disabled.available());
        assert_eq!(
            disabled.create(1280, 720, 60),
            Err("virtual_displays_unavailable")
        );
        let mut displays = fixture(root.path(), true);
        assert!(displays.available());
        for (w, h, fps) in [
            (1281, 720, 60),
            (1280, 721, 60),
            (1280, 720, 241),
            (1280, 720, 10),
        ] {
            assert_eq!(displays.create(w, h, fps), Err("invalid_display_mode"));
        }
        for width in [1280, 1360, 1440, 1920] {
            displays.create(width, 720, 60).unwrap();
        }
        assert_eq!(
            displays.create(2560, 1440, 60),
            Err("virtual_display_limit")
        );
        assert_eq!(
            displays.displays()[0],
            Display {
                id: 1280,
                width: 1280,
                height: 720,
                fps: 60
            }
        );
        assert_eq!(displays.remove(33), Err("virtual_display_not_found"));
        assert!(!root.path().join("released-1280").exists());
        displays.remove(1280).unwrap();
        assert!(!displays.displays().iter().any(|display| display.id == 1280));
        assert!(root.path().join("released-1280").is_file());
        drop(displays);
        for width in [1360, 1440, 1920] {
            assert!(root.path().join(format!("released-{width}")).is_file());
        }
    }

    #[test]
    fn session_release_preserves_local_outputs_and_another_instances_ownership() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = tempfile::tempdir().unwrap();
        let mut displays = fixture(root.path(), true);
        let session = Arc::new(AtomicBool::new(false));
        let next_session = Arc::new(AtomicBool::new(false));
        displays.create(1280, 720, 60).unwrap();
        assert_eq!(displays.creation_capability(true), (Some(1), "available"));
        assert_eq!(
            displays.creation_capability(false),
            (None, "physical_capture_required")
        );
        let remote = displays
            .create_session(1360, 720, 60, session.clone())
            .unwrap();
        let next = displays
            .create_session(1440, 720, 60, next_session.clone())
            .unwrap();
        assert_eq!(displays.session_ids(&session), [remote]);
        assert_eq!(displays.session_ids(&next_session), [next]);
        assert!(displays
            .session_ids(&Arc::new(AtomicBool::new(false)))
            .is_empty());
        displays.clear_session(&session);
        assert!(!displays.contains(remote));
        assert!(displays.contains(next) && displays.contains(1280));
        assert!(root.path().join(format!("released-{remote}")).is_file());
        assert!(!root.path().join(format!("released-{next}")).exists());
        assert!(!root.path().join("released-1280").exists());
    }

    #[test]
    fn verified_multi_mode_is_bound_to_its_session_with_single_mode_fallback() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = tempfile::tempdir().unwrap();
        let mut displays = fixture(root.path(), true);
        let helper = root.path().join("PiuLinkVirtualDisplay");
        let original = fs::read_to_string(&helper).unwrap();
        let script = original.replace(
            "--create)",
            "--create-multi) [ \"$2\" = 1280 ] || exit 1; printf 'READY %s\\n' \"$2\"; IFS= read -r ignored;;\n--create)",
        );
        fs::write(&helper, script).unwrap();
        let session = Arc::new(AtomicBool::new(false));
        let other = Arc::new(AtomicBool::new(false));
        displays.create(1024, 768, 60).unwrap();
        let multi = displays
            .create_session(1280, 720, 60, session.clone())
            .unwrap();
        let fallback = displays
            .create_session(1360, 720, 60, session.clone())
            .unwrap();
        assert!(displays.session_supports_resize(multi, &session));
        assert!(!displays.session_supports_resize(multi, &other));
        assert!(!displays.session_supports_resize(fallback, &session));
        assert!(!displays.session_supports_resize(1024, &session));
        assert_eq!(displays.session_ids(&session), [multi, fallback]);
    }

    #[test]
    fn duplicate_or_invalid_helper_output_cannot_register_a_display() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = tempfile::tempdir().unwrap();
        let mut displays = fixture(root.path(), true);
        displays.create(1280, 720, 60).unwrap();
        assert_eq!(
            displays.create(1280, 720, 60),
            Err("virtual_display_failed")
        );
        assert_eq!(displays.displays().len(), 1);

        let helper = root.path().join("PiuLinkVirtualDisplay");
        for response in [
            "READY +2\\n",
            "READY 0\\n",
            "READY 4294967297\\n",
            "READY 2\\nexcess",
        ] {
            fs::write(
                &helper,
                format!("#!/bin/sh\nprintf '{response}'\nIFS= read -r ignored\n"),
            )
            .unwrap();
            assert!(create(&helper, "--create", 1280, 720, 60).is_err());
        }
    }

    #[test]
    fn helper_failure_surfaces_stderr_instead_of_masking_as_invalid_data() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = tempfile::tempdir().unwrap();
        let helper = root.path().join("PiuLinkVirtualDisplay");
        fs::write(
            &helper,
            "#!/bin/sh\nprintf 'PiuLink virtual display: test readiness failure\\n' >&2\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        let error = create(&helper, "--create", 3840, 2160, 90).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("test readiness failure"),
            "expected stderr in error message, got: {message}"
        );
    }
}
