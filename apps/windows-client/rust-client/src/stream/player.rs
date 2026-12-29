use serde::Deserialize;
use std::{
    collections::VecDeque,
    env,
    fs::{self, OpenOptions},
    io::{BufReader, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::PathBuf,
    process::{Child, ChildStderr, Command, ExitStatus, Stdio},
    ptr::null,
    sync::{atomic::AtomicBool, Arc, Mutex},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    System::JobObjects::*,
    UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE},
};
use zeroize::Zeroizing;

use super::{
    cancelled,
    launch::NegotiatedLaunch,
    pipe::{EnginePipe, ReadStatus},
    wait, CANCELLED,
};

pub(super) struct Player(PathBuf);

pub(crate) fn edit_key_mappings() -> Result<(), String> {
    Player::find()?
        .command()
        .arg("--piulink-key-mappings")
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("无法打开按键映射（{error}）。"))
}

impl Player {
    pub fn find() -> Result<Self, String> {
        let executable = env::current_exe().map_err(|_| "无法定位当前客户端。")?;
        let player = executable.with_file_name("PiuLink-Stream-Rust.exe");
        if player.is_file() {
            Ok(Self(player))
        } else {
            Err("找不到整合端播放器。请修复 PiuLink 安装。".into())
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.0);
        let theme = if crate::settings::load_matte_theme().is_dark() {
            "dark"
        } else {
            "light"
        };
        command.env("PIULINK_PLAYER_APPEARANCE", theme);
        command.env(
            "PIULINK_CURSOR_SCALE",
            crate::settings::load_cursor_scale_percent().to_string(),
        );
        if let Some(parent) = self.0.parent() {
            command.current_dir(parent);
        }
        command
    }

    pub fn launch(
        &self,
        parameters: &NegotiatedLaunch<'_>,
        pipe: &EnginePipe,
        live: bool,
        auto_reconnect: bool,
        virtual_file_drag: bool,
        profile_id: Option<uuid::Uuid>,
    ) -> Result<Session, String> {
        let payload = Zeroizing::new(
            serde_json::to_vec(parameters).map_err(|_| "无法编码串流会话画面参数。")?,
        );
        let mut command = self.command();
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .env("PIULINK_ENGINE_PIPE", &pipe.name)
            .env(
                "PIULINK_SESSION_RECONNECT",
                if auto_reconnect { "1" } else { "0" },
            )
            .env("PIULINK_SESSION_MICROPHONE", "1")
            .env(
                "PIULINK_SESSION_DISPLAY_CONTROL",
                if live { "1" } else { "0" },
            )
            .env(
                "PIULINK_VIRTUAL_FILE_DRAG",
                if virtual_file_drag { "1" } else { "0" },
            );
        if let Some(id) = profile_id {
            command.env("PIULINK_PROFILE_ID", id.to_string());
        }
        if let Some(spec) = parameters
            .key_map
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            command.arg("--key-map").arg(spec);
        }
        let job = create_job()?;
        let mut child = command.spawn().map_err(|_| "无法启动整合端播放器。")?;
        let last_stderr = spawn_stderr_tail(child.stderr.take());
        let mut session = Session {
            child,
            _job: job,
            last_stderr,
        };
        if unsafe {
            AssignProcessToJobObject(session._job.as_raw_handle(), session.child.as_raw_handle())
        } == 0
        {
            let _ = session.child.kill();
            let _ = session.child.wait();
            return Err("无法将播放器加入可清理的串流会话。".into());
        }
        let mut pipe = session
            .child
            .stdin
            .take()
            .ok_or("播放器没有打开私有会话通道。")?;
        pipe.write_all(&payload)
            .and_then(|()| pipe.write_all(b"\n"))
            .map_err(|_| "无法向播放器传递会话参数。")?;
        Ok(session)
    }
}
const STDERR_RING_CAP: usize = 64;
const STDERR_LINE_MAX_CHARS: usize = 512;
const STDERR_LOG_MAX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Default)]
struct StderrTail {
    lines: VecDeque<String>,
    eof: bool,
}

pub(super) struct Session {
    child: Child,
    _job: OwnedHandle,
    last_stderr: Arc<(Mutex<StderrTail>, std::sync::Condvar)>,
}

fn open_player_stderr_log() -> Option<std::fs::File> {
    let base = env::var_os("LOCALAPPDATA")?;
    let dir = PathBuf::from(base)
        .join("ATIPiu Labs")
        .join("PiuLink Client")
        .join("logs");
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("player-stderr.log");
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() >= STDERR_LOG_MAX_BYTES {
            let backup = dir.join("player-stderr.log.1");
            let _ = fs::remove_file(&backup);
            let _ = fs::rename(&path, &backup);
        }
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()
}

fn spawn_stderr_tail(
    stderr: Option<ChildStderr>,
) -> Arc<(Mutex<StderrTail>, std::sync::Condvar)> {
    let tail = Arc::new((Mutex::new(StderrTail::default()), std::sync::Condvar::new()));
    if let Some(stderr) = stderr {
        let tail_ref = Arc::clone(&tail);
        let _ = thread::Builder::new()
            .name("pl-player-stderr".into())
            .spawn(move || {
                use std::io::BufRead as _;
                let mut reader = BufReader::new(stderr);
                let mut buf = Vec::with_capacity(256);
                let mut log_file = open_player_stderr_log();
                if let Some(ref mut file) = log_file {
                    let ts = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let _ = writeln!(file, "--- player session start ts={ts} ---");
                }
                loop {
                    buf.clear();
                    match reader.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let line = String::from_utf8_lossy(&buf);
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }
                            let mut clipped =
                                trimmed.chars().take(STDERR_LINE_MAX_CHARS).collect::<String>();
                            if trimmed.chars().count() > STDERR_LINE_MAX_CHARS {
                                clipped.push_str("...");
                            }
                            if let Some(ref mut file) = log_file {
                                let ts = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .unwrap_or_default();
                                let _ = writeln!(
                                    file,
                                    "[{}.{:03}] {}",
                                    ts.as_secs(),
                                    ts.subsec_millis(),
                                    clipped
                                );
                            }
                            if let Ok(mut guard) = tail_ref.0.lock() {
                                if guard.lines.len() >= STDERR_RING_CAP {
                                    guard.lines.pop_front();
                                }
                                guard.lines.push_back(clipped);
                            }
                        }
                    }
                }
                if let Ok(mut guard) = tail_ref.0.lock() {
                    guard.eof = true;
                    tail_ref.1.notify_all();
                }
            });
    } else if let Ok(mut guard) = tail.0.lock() {
        guard.eof = true;
    }
    tail
}

pub(super) enum StartOutcome {
    Presented,
    Interrupted,
}

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(25);
const MINIMIZED_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(25);
const MINIMIZED_HARD_TIMEOUT: Duration = Duration::from_secs(300);
const PROGRESS_WAITING_FRAME: &str = "正在等待远端画面…";
const PROGRESS_MINIMIZED_PAUSED: &str = "播放器窗口已最小化，暂停首帧等待（恢复窗口后继续）…";

struct StartupWatchdog {
    first_frame_timeout: Duration,
    health_timeout: Duration,
    hard_timeout: Duration,
    started_at: Instant,
    first_frame_deadline: Instant,
    last_health_at: Instant,
    minimized: bool,
}

impl StartupWatchdog {
    fn new(now: Instant) -> Self {
        Self::with_timeouts(
            now,
            FIRST_FRAME_TIMEOUT,
            MINIMIZED_HEARTBEAT_TIMEOUT,
            MINIMIZED_HARD_TIMEOUT,
        )
    }

    fn with_timeouts(
        now: Instant,
        first_frame_timeout: Duration,
        health_timeout: Duration,
        hard_timeout: Duration,
    ) -> Self {
        Self {
            first_frame_timeout,
            health_timeout,
            hard_timeout,
            started_at: now,
            first_frame_deadline: now + first_frame_timeout,
            last_health_at: now,
            minimized: false,
        }
    }

    fn on_event(&mut self, event: StartupEvent, now: Instant) -> Option<&'static str> {
        self.last_health_at = now;
        match event {
            StartupEvent::Minimized => {
                if !self.minimized {
                    self.minimized = true;
                    Some(PROGRESS_MINIMIZED_PAUSED)
                } else {
                    None
                }
            }
            StartupEvent::Waiting => {
                if self.minimized {
                    self.minimized = false;
                    self.first_frame_deadline = now + self.first_frame_timeout;
                    Some(PROGRESS_WAITING_FRAME)
                } else {
                    None
                }
            }
            StartupEvent::Pending | StartupEvent::Presented => None,
        }
    }

    fn check_timeout(&self, now: Instant, disconnected: bool) -> Result<(), String> {
        if self.minimized {
            if now >= self.last_health_at + self.health_timeout {
                return Err(if disconnected {
                    "播放器在显示远端首帧前关闭了控制通道。"
                } else {
                    "播放器最小化期间失去响应，等待首帧超时。"
                }
                .into());
            }
            if now >= self.started_at + self.hard_timeout {
                return Err(
                    "播放器窗口长时间保持最小化，等待首帧已超时，请恢复窗口后重新连接。".into(),
                );
            }
            return Ok(());
        }
        if now >= self.first_frame_deadline {
            return Err(if disconnected {
                "播放器在显示远端首帧前关闭了控制通道。"
            } else {
                "等待播放器显示远端首帧超时。"
            }
            .into());
        }
        Ok(())
    }
}

impl Session {
    pub fn startup(
        &mut self,
        pipe: &mut EnginePipe,
        cancel: &AtomicBool,
        on_progress: &dyn Fn(&'static str),
    ) -> Result<StartOutcome, String> {
        let mut watchdog = StartupWatchdog::new(Instant::now());
        let mut connected = false;
        let mut disconnected = false;
        loop {
            cancelled(cancel)?;
            if let Some(exit) = self.poll()? {
                if exit.success() {
                    return Err(CANCELLED.into());
                }
                if exit.code() == Some(10) {
                    return Ok(StartOutcome::Interrupted);
                }
                return Err(match self.last_error() {
                    Some(ref detail) if detail.contains("0xC00D5212") || detail.contains("未找到合适的转换") => {
                        format!("当前电脑缺少所选视频编码（HEVC/AV1）的系统解码器，请在设置中切换为 H.264 后重试。（{detail}）")
                    }
                    Some(detail) => format!("播放器在显示远端首帧前退出（状态 {exit}：{detail}）。"),
                    None => format!("播放器在显示远端首帧前退出（状态 {exit}）。"),
                });
            }
            if !connected {
                connected = pipe.poll_connection(self.child.id())?;
            }
            let now = Instant::now();
            if connected && !disconnected {
                match pipe.read()? {
                    ReadStatus::Line(message) => {
                        let event = startup_notice(&message)?;
                        if event == StartupEvent::Presented {
                            return Ok(StartOutcome::Presented);
                        }
                        if let Some(status) = watchdog.on_event(event, now) {
                            on_progress(status);
                        }
                    }
                    ReadStatus::Pending => {}
                    ReadStatus::Closed => disconnected = true,
                }
            }
            watchdog.check_timeout(now, disconnected)?;
            wait(cancel, Duration::from_millis(10))?;
        }
    }

    pub fn last_error(&self) -> Option<String> {
        // Wait briefly for the stderr reader to reach EOF so we capture the
        // final diagnostic line rather than an earlier non-fatal message.
        let deadline = Instant::now() + Duration::from_millis(120);
        let (lock, cvar) = &*self.last_stderr;
        let mut guard = lock.lock().ok()?;
        while !guard.eof {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let Ok((next, wait_res)) = cvar.wait_timeout(guard, remaining) else {
                return None;
            };
            guard = next;
            if wait_res.timed_out() {
                break;
            }
        }
        summarize_stderr_lines(&guard.lines)
    }

    pub fn poll(&mut self) -> Result<Option<ExitStatus>, String> {
        self.child
            .try_wait()
            .map_err(|_| "无法读取播放器的退出状态。".into())
    }

    pub fn stop(&mut self) -> Result<(), String> {
        let mut status = self.poll()?;
        if status.is_none() {
            unsafe {
                EnumWindows(Some(close_process_window), self.child.id() as LPARAM);
            }
            let deadline = Instant::now() + Duration::from_secs(4);
            while status.is_none() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(15));
                status = self.poll()?;
            }
        }
        if let Some(status) = status {
            return status.success().then_some(()).ok_or_else(|| {
                match self.last_error() {
                    Some(err) => format!("播放器退出异常（{status}：{err}）。"),
                    None => format!("播放器退出异常（{status}）。"),
                }
            });
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        Err("播放器未在时间内正常退出，请手动重连。".into())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartupNotice {
    protocol_version: u8,
    phase: Option<String>,
    #[serde(default)]
    first_frame: bool,
    #[serde(default)]
    minimized: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum StartupEvent {
    Presented,
    Minimized,
    Waiting,
    Pending,
}

fn startup_notice(message: &[u8]) -> Result<StartupEvent, String> {
    let notice: StartupNotice =
        serde_json::from_slice(message).map_err(|_| "播放器返回了无效的启动事件。")?;
    if notice.protocol_version != 1 {
        return Err("播放器的串流控制协议版本不受支持。".into());
    }
    match (
        notice.phase.as_deref(),
        notice.first_frame,
        notice.minimized,
    ) {
        (Some("playing"), true, false) => Ok(StartupEvent::Presented),
        (_, true, _) => Err("播放器返回了无效的首帧事件。".into()),
        (Some("waitingForPresentation"), false, true) => Ok(StartupEvent::Minimized),
        (Some("waitingForPresentation"), false, false) => Ok(StartupEvent::Waiting),
        _ => Ok(StartupEvent::Pending),
    }
}

fn is_stderr_note_line(line: &str) -> bool {
    line.starts_with("note:")
}

fn is_backtrace_header(line: &str) -> bool {
    line.eq_ignore_ascii_case("stack backtrace:") || line.eq_ignore_ascii_case("backtrace:")
}

fn summarize_stderr_lines(lines: &VecDeque<String>) -> Option<String> {
    if let Some(panic_idx) = lines
        .iter()
        .rposition(|line| line.trim().contains("panicked at "))
    {
        let header = lines[panic_idx].trim();
        let mut payload = Vec::new();
        for line in lines.iter().skip(panic_idx + 1) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if is_backtrace_header(trimmed)
                || is_stderr_note_line(trimmed)
                || trimmed.contains("panicked at ")
            {
                break;
            }
            payload.push(trimmed);
            if payload.len() >= 3 {
                break;
            }
        }
        return if payload.is_empty() {
            Some(header.to_owned())
        } else {
            Some(format!("{header} | {}", payload.join(" / ")))
        };
    }

    for line in lines.iter().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() || is_stderr_note_line(trimmed) || is_backtrace_header(trimmed) {
            continue;
        }
        return Some(trimmed.to_owned());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_stderr_lines_preserves_panic_location_and_skips_backtrace_note() {
        // 1. Empty stderr.
        assert_eq!(summarize_stderr_lines(&VecDeque::new()), None);

        // 2. Single ordinary diagnostic line.
        let simple = VecDeque::from(["PiuLink player: D3D11 device lost".to_string()]);
        assert_eq!(
            summarize_stderr_lines(&simple).as_deref(),
            Some("PiuLink player: D3D11 device lost")
        );

        // 3. Standard panic + RUST_BACKTRACE hint note.
        let standard_panic = VecDeque::from([
            "thread 'main' panicked at src/window/mod.rs:42:13:".to_string(),
            "swapchain creation failed".to_string(),
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace"
                .to_string(),
        ]);
        assert_eq!(
            summarize_stderr_lines(&standard_panic).as_deref(),
            Some("thread 'main' panicked at src/window/mod.rs:42:13: | swapchain creation failed")
        );

        // 4. Panic with RUST_BACKTRACE=1 stack frames and trailing omitted-details note.
        let backtrace_panic = VecDeque::from([
            "thread 'main' panicked at src/d3d.rs:88:9:".to_string(),
            "device removed: DXGI_ERROR_DEVICE_HUNG".to_string(),
            "stack backtrace:".to_string(),
            "   0: std::panicking::begin_panic_handler".to_string(),
            "   1: core::panicking::panic_fmt".to_string(),
            "note: Some details are omitted, run with `RUST_BACKTRACE=full` for a verbose backtrace."
                .to_string(),
        ]);
        assert_eq!(
            summarize_stderr_lines(&backtrace_panic).as_deref(),
            Some("thread 'main' panicked at src/d3d.rs:88:9: | device removed: DXGI_ERROR_DEVICE_HUNG")
        );

        // 5. Multi-line panic reason (e.g. assert_eq! failure) preserves full core message.
        let multiline_panic = VecDeque::from([
            "thread 'worker' panicked at src/render.rs:120:5:".to_string(),
            "assertion `left == right` failed".to_string(),
            "  left: 1920".to_string(),
            " right: 1280".to_string(),
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace"
                .to_string(),
        ]);
        assert_eq!(
            summarize_stderr_lines(&multiline_panic).as_deref(),
            Some(
                "thread 'worker' panicked at src/render.rs:120:5: | assertion `left == right` failed / left: 1920 / right: 1280"
            )
        );

        // 6. Note-only stderr should not surface bare `note:` lines as the core error.
        let note_only = VecDeque::from([
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace"
                .to_string(),
            "note: Some details are omitted, run with `RUST_BACKTRACE=full` for a verbose backtrace."
                .to_string(),
        ]);
        assert_eq!(summarize_stderr_lines(&note_only), None);
    }

    #[test]
    fn startup_requires_an_explicit_playing_first_frame_on_protocol_v1() {
        for unrelated in [
            br#"{"protocolVersion":1,"phase":"playing","firstFrame":false}"#.as_slice(),
            br#"{"protocolVersion":1,"phase":"playing"}"#,
            br#"{"protocolVersion":1,"microphoneRequested":true}"#,
        ] {
            assert_eq!(startup_notice(unrelated).unwrap(), StartupEvent::Pending);
        }
        assert_eq!(
            startup_notice(br#"{"protocolVersion":1,"phase":"playing","firstFrame":true}"#)
                .unwrap(),
            StartupEvent::Presented
        );
        assert_eq!(
            startup_notice(br#"{"protocolVersion":1,"phase":"waitingForPresentation","firstFrame":false,"minimized":true}"#)
                .unwrap(),
            StartupEvent::Minimized
        );
        assert_eq!(
            startup_notice(br#"{"protocolVersion":1,"phase":"waitingForPresentation","firstFrame":false,"minimized":false}"#)
                .unwrap(),
            StartupEvent::Waiting
        );
        for invalid in [
            br#"{"protocolVersion":1,"phase":"waiting","firstFrame":true}"#.as_slice(),
            br#"{"protocolVersion":2,"phase":"playing","firstFrame":true}"#,
            br#"{"protocolVersion":1,"phase":"playing","firstFrame":"true"}"#,
        ] {
            assert!(startup_notice(invalid).is_err());
        }
    }

    #[test]
    fn minimized_heartbeat_cannot_extend_startup_indefinitely_and_reports_paused_state() {
        let t0 = Instant::now();
        let mut watchdog = StartupWatchdog::with_timeouts(
            t0,
            Duration::from_secs(25),
            Duration::from_secs(25),
            Duration::from_secs(300),
        );

        // Entering minimized emits explicit paused status only once.
        let first_status = watchdog.on_event(StartupEvent::Minimized, t0 + Duration::from_secs(1));
        assert_eq!(first_status, Some(PROGRESS_MINIMIZED_PAUSED));
        assert_eq!(
            watchdog.on_event(StartupEvent::Minimized, t0 + Duration::from_secs(2)),
            None
        );

        // Continuous 1s minimized heartbeats keep health alive past 25s,
        // but MUST hit the hard cap at 300s rather than extending forever.
        for sec in 3..300 {
            let now = t0 + Duration::from_secs(sec);
            assert_eq!(watchdog.on_event(StartupEvent::Minimized, now), None);
            assert!(watchdog.check_timeout(now, false).is_ok());
        }
        let at_cap = t0 + Duration::from_secs(300);
        watchdog.on_event(StartupEvent::Minimized, at_cap);
        let err = watchdog.check_timeout(at_cap, false).unwrap_err();
        assert!(err.contains("最小化"), "unexpected error: {err}");
    }

    #[test]
    fn minimized_player_stalling_fails_on_health_timeout_and_restore_resumes_25s_timeout() {
        let t0 = Instant::now();
        // 1. If minimized player stops sending heartbeats, fail on 25s health timeout (not 300s).
        let mut stalled = StartupWatchdog::with_timeouts(
            t0,
            Duration::from_secs(25),
            Duration::from_secs(25),
            Duration::from_secs(300),
        );
        stalled.on_event(StartupEvent::Minimized, t0 + Duration::from_secs(2));
        assert!(stalled.check_timeout(t0 + Duration::from_secs(26), false).is_ok());
        let stall_err = stalled
            .check_timeout(t0 + Duration::from_secs(27), false)
            .unwrap_err();
        assert!(stall_err.contains("失去响应"), "unexpected error: {stall_err}");

        // 2. Restoring window emits waiting-for-frame status again and enforces 25s timeout if no first frame arrives.
        let mut restored = StartupWatchdog::with_timeouts(
            t0,
            Duration::from_secs(25),
            Duration::from_secs(25),
            Duration::from_secs(300),
        );
        assert_eq!(
            restored.on_event(StartupEvent::Minimized, t0 + Duration::from_secs(5)),
            Some(PROGRESS_MINIMIZED_PAUSED)
        );
        assert_eq!(
            restored.on_event(StartupEvent::Waiting, t0 + Duration::from_secs(40)),
            Some(PROGRESS_WAITING_FRAME)
        );
        // Subsequent non-minimized waiting heartbeats must NOT extend the 25s first-frame deadline.
        assert_eq!(
            restored.on_event(StartupEvent::Waiting, t0 + Duration::from_secs(60)),
            None
        );
        assert!(restored.check_timeout(t0 + Duration::from_secs(64), false).is_ok());
        let timeout_err = restored
            .check_timeout(t0 + Duration::from_secs(65), false)
            .unwrap_err();
        assert_eq!(timeout_err, "等待播放器显示远端首帧超时。");
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

unsafe extern "system" fn close_process_window(
    window: HWND,
    pid: LPARAM,
) -> windows_sys::core::BOOL {
    let mut owner = 0u32;
    unsafe {
        GetWindowThreadProcessId(window, &mut owner);
    }
    if owner as LPARAM == pid {
        unsafe {
            PostMessageW(window, WM_CLOSE, 0, 0);
        }
    }
    1
}

fn create_job() -> Result<OwnedHandle, String> {
    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err("无法创建播放器会话。".into());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut information = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    information.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe {
        SetInformationJobObject(
            handle.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&information as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&information) as u32,
        )
    } == 0
    {
        return Err("无法设置播放器退出时的进程清理。".into());
    }
    Ok(handle)
}
