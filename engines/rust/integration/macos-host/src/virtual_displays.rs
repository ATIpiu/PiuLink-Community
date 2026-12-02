//! Owner-managed virtual displays live only as long as their helper's stdin.

use serde::{Deserialize, Serialize};
use std::{
    io::{self, ErrorKind, Read},
    os::fd::{AsRawFd, RawFd},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const CAPACITY: usize = 4;
const PROBE_TIMEOUT: Duration = Duration::from_secs(1);
const PROBE_TTL: Duration = Duration::from_secs(2);
const CREATE_TIMEOUT: Duration = Duration::from_secs(4);
const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(10);
const RESPONSE_LIMIT: usize = 64;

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
}

type CommandResult<T> = Result<T, &'static str>;

pub(crate) struct VirtualDisplays {
    helper: Option<PathBuf>,
    capability: Option<(Instant, bool)>,
    displays: Vec<(Display, Helper)>,
}

impl VirtualDisplays {
    pub(crate) fn new(capture: &Path, enabled: bool) -> Self {
        Self {
            helper: enabled.then(|| capture.with_file_name("PiuLinkVirtualDisplay")),
            capability: None,
            displays: Vec::new(),
        }
    }

    pub(crate) fn available(&mut self) -> bool {
        let Some(helper) = self.helper.as_ref() else {
            return false;
        };
        if let Some((cached, available)) = self.capability {
            if cached.elapsed() < PROBE_TTL {
                return available;
            }
        }
        let available = check(helper).unwrap_or(false);
        self.capability = Some((Instant::now(), available));
        available
    }

    pub(crate) fn displays(&mut self) -> Vec<Display> {
        self.displays
            .retain_mut(|(_, process)| matches!(process.child.try_wait(), Ok(None)));
        self.displays.iter().map(|(display, _)| *display).collect()
    }

    pub(crate) fn create(&mut self, width: u32, height: u32, fps: u32) -> CommandResult<()> {
        if !(320..=3840).contains(&width)
            || !(240..=2160).contains(&height)
            || width % 2 != 0
            || height % 2 != 0
            || !(24..=120).contains(&fps)
        {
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
        let (id, process) =
            create(helper, width, height, fps).map_err(|_| "virtual_display_failed")?;
        if existing.iter().any(|display| display.id == id) {
            return Err("virtual_display_failed");
        }
        self.displays.push((
            Display {
                id,
                width,
                height,
                fps,
            },
            process,
        ));
        Ok(())
    }

    pub(crate) fn remove(&mut self, id: u32) -> CommandResult<()> {
        self.displays();
        let index = self
            .displays
            .iter()
            .position(|(display, _)| display.id == id)
            .ok_or("virtual_display_not_found")?;
        self.displays.remove(index);
        Ok(())
    }

    pub(crate) fn clear(&mut self) {
        self.displays.clear();
    }
}

struct Helper {
    child: Child,
    stdin: Option<ChildStdin>,
}

impl Helper {
    fn launch(path: &Path, arguments: &[&str], hold: bool) -> io::Result<Self> {
        let mut child = Command::new(path)
            .args(arguments)
            .stdin(if hold { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take();
        Ok(Self { child, stdin })
    }

    fn read(&mut self, deadline: Instant, stop_at_line: bool) -> io::Result<Vec<u8>> {
        let mut stdout = self.child.stdout.take().ok_or(ErrorKind::BrokenPipe)?;
        set_nonblocking(stdout.as_raw_fd())?;
        let mut output = Vec::with_capacity(RESPONSE_LIMIT);
        let mut bytes = [0; RESPONSE_LIMIT + 1];
        loop {
            if Instant::now() >= deadline {
                return Err(ErrorKind::TimedOut.into());
            }
            let capacity = bytes.len().min(RESPONSE_LIMIT + 1 - output.len());
            match stdout.read(&mut bytes[..capacity]) {
                Ok(0) => return Ok(output),
                Ok(count) => {
                    output.extend_from_slice(&bytes[..count]);
                    if output.len() > RESPONSE_LIMIT {
                        return Err(ErrorKind::InvalidData.into());
                    }
                    if stop_at_line && output.contains(&b'\n') {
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
                Some(_) => return Err(io::Error::other("virtual display helper failed")),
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

fn check(path: &Path) -> io::Result<bool> {
    let mut helper = Helper::launch(path, &["--check"], false)?;
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let output = helper.read(deadline, false)?;
    helper.wait_success(deadline)?;
    let capability: Capability = serde_json::from_slice(&output)?;
    Ok(capability.available)
}

fn create(path: &Path, width: u32, height: u32, fps: u32) -> io::Result<(u32, Helper)> {
    let mut helper = Helper::launch(
        path,
        &[
            "--create",
            &width.to_string(),
            &height.to_string(),
            &fps.to_string(),
        ],
        true,
    )?;
    let output = helper.read(Instant::now() + CREATE_TIMEOUT, true)?;
    let id = std::str::from_utf8(&output)
        .ok()
        .and_then(|line| line.strip_prefix("READY ")?.strip_suffix('\n'))
        .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|id| id.parse::<u32>().ok())
        .filter(|id| *id != 0)
        .ok_or(ErrorKind::InvalidData)?;
    if helper.child.try_wait()?.is_some() {
        return Err(ErrorKind::BrokenPipe.into());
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
    use std::{fs, os::unix::fs::PermissionsExt};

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
            (1280, 720, 121),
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
    fn duplicate_or_invalid_helper_output_cannot_register_a_display() {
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
            assert!(create(&helper, 1280, 720, 60).is_err());
        }
    }
}
