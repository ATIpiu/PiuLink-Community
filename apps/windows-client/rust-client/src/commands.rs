use serde::{Deserialize, Serialize};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroize;

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: Option<String>,
    pub name: String,
    pub address: String,
    pub stream_settings: Option<StreamSettings>,
    pub display_id: Option<String>,
}

impl Device {
    pub fn target(&self) -> &str {
        self.id.as_deref().unwrap_or(&self.address)
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamSettings {
    pub resolution: String,
    pub frames_per_second: u16,
    pub bitrate_kbps: u32,
    pub auto_bitrate: bool,
    pub auto_bitrate_preference: String,
    pub video_codec: String,
    pub display_mode: String,
    pub audio_configuration: String,
    pub enable_hdr: bool,
    pub desktop_mouse_mode: bool,
    pub play_audio_on_host: bool,
    pub enable_vsync: bool,
    pub share_clipboard: bool,
}

impl Default for StreamSettings {
    fn default() -> Self {
        Self {
            resolution: "1280x720".into(),
            frames_per_second: 60,
            bitrate_kbps: 20_000,
            auto_bitrate: true,
            auto_bitrate_preference: "balanced".into(),
            video_codec: "auto".into(),
            display_mode: "fullscreen".into(),
            audio_configuration: "stereo".into(),
            enable_hdr: false,
            desktop_mouse_mode: true,
            play_audio_on_host: false,
            enable_vsync: true,
            share_clipboard: true,
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Display {
    pub device_id: String,
    pub name: String,
}

#[derive(Deserialize)]
struct DisplayInventory {
    displays: Vec<Display>,
}

pub enum Action {
    LoadDevices,
    Discover,
    Save(String, String),
    #[cfg(windows)]
    Edit(String, String, String),
    Configure(String, StreamSettings, Option<String>),
    Remove(String),
    Pair(String, String),
    Apps(String),
    Displays(String),
    Stream {
        target: String,
        app: String,
        display: Option<String>,
        settings: StreamSettings,
        privacy: bool,
    },
    Wake(String),
    Quit(String),
}

pub enum Reply {
    Devices(Vec<Device>),
    Discovered(Vec<Device>),
    Saved(Device),
    Configured(Device),
    Removed,
    Paired,
    Apps(Vec<String>),
    Displays(Vec<Display>),
    StreamClosed,
    Woken,
    ClosedRemoteApp,
    Cancelled,
}

#[derive(Deserialize)]
pub struct Prompt {
    pub id: u64,
    pub kind: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub status: String,
    pub sequence: Option<u32>,
    pub text: Option<String>,
}

#[derive(Serialize)]
pub struct Answer {
    pub id: u64,
    pub decision: &'static str,
    pub password: Option<String>,
    pub sequence: Option<u32>,
    pub text: Option<String>,
    pub applied: bool,
}

impl Drop for Answer {
    fn drop(&mut self) {
        self.password.zeroize();
        self.text.zeroize();
    }
}

pub struct Backend {
    executable: PathBuf,
}

impl Backend {
    pub fn beside(executable: &Path) -> Self {
        Self {
            executable: executable.with_file_name("piulink.exe"),
        }
    }

    pub fn call(
        &self,
        action: Action,
        cancelled: &AtomicBool,
        prompt: impl Fn(Prompt, mpsc::Sender<Answer>) + Send,
    ) -> Result<Reply, String> {
        #[cfg(windows)]
        {
            use crate::{devices, native_session};
            match &action {
                Action::LoadDevices
                | Action::Discover
                | Action::Configure(..)
                | Action::Remove(..)
                | Action::Wake(..) => return devices::handle(action, cancelled),
                Action::Edit(id, name, address) => {
                    return devices::edit(id, name, address, cancelled)
                }
                Action::Save(name, address) => match devices::save(name, address, cancelled) {
                    Ok(result) => return Ok(result),
                    Err(devices::SaveError::InviteRouteUnavailable) => {}
                    Err(error) => return Err(error.message()),
                },
                Action::Pair(target, pin) => {
                    let metadata = devices::target_metadata(target)?;
                    if metadata.invite_link.is_none() {
                        let target =
                            devices::Endpoint::parse(&metadata.raw_address)?.moonlight_target();
                        match native_session::pair(&target, pin, cancelled)? {
                            native_session::NativePair::Paired => return Ok(Reply::Paired),
                            native_session::NativePair::Cancelled => return Ok(Reply::Cancelled),
                            native_session::NativePair::Unsupported => {}
                        }
                    }
                }
                Action::Apps(target) | Action::Displays(target) | Action::Quit(target) => {
                    let metadata = devices::target_metadata(target)?;
                    if metadata.invite_link.is_none() {
                        let address =
                            devices::Endpoint::parse(&metadata.raw_address)?.moonlight_target();
                        let result = match &action {
                            Action::Apps(_) => native_session::apps(&address).map(Reply::Apps),
                            Action::Displays(_) => {
                                native_session::displays(&address).map(|displays| {
                                    Reply::Displays(
                                        displays
                                            .into_iter()
                                            .map(|display| Display {
                                                device_id: display.id,
                                                name: display.name,
                                            })
                                            .collect(),
                                    )
                                })
                            }
                            _ => native_session::quit(&address).map(|()| Reply::ClosedRemoteApp),
                        };
                        return if cancelled.load(Ordering::Relaxed) {
                            Ok(Reply::Cancelled)
                        } else {
                            result
                        };
                    }
                }
                _ => {}
            }
        }
        let (args, input) = action.arguments()?;
        let native_stream = matches!(&action, Action::Stream { .. });
        let raw = run(
            &self.executable,
            &args,
            input,
            cancelled,
            native_stream.then_some(prompt),
        )?;
        if raw.cancelled {
            return Ok(Reply::Cancelled);
        }
        let parse_error = |err| format!("无法读取客户端服务响应（{err}）。");
        match action {
            Action::LoadDevices => serde_json::from_slice(&raw.stdout)
                .map(Reply::Devices)
                .map_err(parse_error),
            Action::Discover => serde_json::from_slice(&raw.stdout)
                .map(Reply::Discovered)
                .map_err(parse_error),
            Action::Save(..) => serde_json::from_slice(&raw.stdout)
                .map(Reply::Saved)
                .map_err(parse_error),
            #[cfg(windows)]
            Action::Edit(..) => unreachable!("native profile editing is handled by Rust"),
            Action::Configure(..) => serde_json::from_slice(&raw.stdout)
                .map(Reply::Configured)
                .map_err(parse_error),
            Action::Apps(..) => serde_json::from_slice(&raw.stdout)
                .map(Reply::Apps)
                .map_err(parse_error),
            Action::Displays(..) => serde_json::from_slice::<DisplayInventory>(&raw.stdout)
                .map(|inventory| Reply::Displays(inventory.displays))
                .map_err(parse_error),
            Action::Remove(..) => Ok(Reply::Removed),
            Action::Pair(..) => Ok(Reply::Paired),
            Action::Stream { .. } => Ok(Reply::StreamClosed),
            Action::Wake(..) => Ok(Reply::Woken),
            Action::Quit(..) => Ok(Reply::ClosedRemoteApp),
        }
    }
}

impl Action {
    fn arguments(&self) -> Result<(Vec<String>, Option<&str>), String> {
        let (args, input) = match self {
            Self::LoadDevices => (vec!["hosts", "--json"], None),
            Self::Discover => (vec!["discover", "--json"], None),
            Self::Save(label, target) => (
                vec!["save-host", label, "--target-stdin", "--json"],
                Some(target.as_str()),
            ),
            #[cfg(windows)]
            Self::Edit(..) => return Err("设备编辑由本机控制端处理。".into()),
            Self::Remove(id) => (vec!["remove-host", id, "--json"], None),
            Self::Configure(id, settings, display) => {
                let mut arguments = vec!["configure-host".into(), id.clone()];
                arguments.extend(settings.options(display.as_deref(), None)?);
                arguments.push("--json".into());
                return Ok((arguments, None));
            }
            Self::Pair(target, pin) => (vec!["pair", target, "--pin-stdin"], Some(pin.as_str())),
            Self::Apps(target) => (vec!["apps", target, "--json"], None),
            Self::Displays(target) => (vec!["displays", target, "--json"], None),
            Self::Wake(target) => (vec!["wake", target], None),
            Self::Quit(target) => (vec!["quit", target], None),
            Self::Stream {
                target,
                app,
                display,
                settings,
                privacy,
            } => {
                return Ok((
                    settings.stream_args(target, app, display.as_deref(), *privacy)?,
                    None,
                ))
            }
        };
        Ok((args.into_iter().map(str::to_owned).collect(), input))
    }
}

impl StreamSettings {
    fn stream_args(
        &self,
        target: &str,
        app: &str,
        display: Option<&str>,
        privacy: bool,
    ) -> Result<Vec<String>, String> {
        let mut args: Vec<String> = ["stream", target, app]
            .into_iter()
            .map(str::to_owned)
            .collect();
        args.extend(self.options(display, Some(privacy))?);
        Ok(args)
    }

    fn options(&self, display: Option<&str>, privacy: Option<bool>) -> Result<Vec<String>, String> {
        // CLI support retains the same validation as the legacy client. Check
        // the user-entered values here so a bad setting does not open a session.
        let valid_dimension = |value: &str| {
            matches!(value.parse::<u32>(), Ok(100..=99999))
                && value.bytes().all(|byte| byte.is_ascii_digit())
                && !value.starts_with('0')
        };
        if !self
            .resolution
            .split_once('x')
            .is_some_and(|(width, height)| valid_dimension(width) && valid_dimension(height))
        {
            return Err("分辨率请使用 WIDTHxHEIGHT 格式，例如 1920x1080。".into());
        }
        if !(10..=480).contains(&self.frames_per_second)
            || !(500..=500_000).contains(&self.bitrate_kbps)
        {
            return Err("帧率须为 10–480，码率须为 500–500000 Kbps。".into());
        }
        let mut args = Vec::new();
        let mut option = |name: &str, value: &str| {
            args.extend([name.into(), value.into()]);
        };
        let toggle = |value| if value { "on" } else { "off" };
        option("--resolution", &self.resolution);
        option("--fps", &self.frames_per_second.to_string());
        // The manual value is also the negotiated ceiling in automatic mode.
        option("--bitrate", &self.bitrate_kbps.to_string());
        if self.auto_bitrate {
            option("--auto-bitrate", &self.auto_bitrate_preference);
        }
        option("--display-mode", &self.display_mode);
        option("--codec", &self.video_codec);
        option("--audio", &self.audio_configuration);
        option("--hdr", toggle(self.enable_hdr));
        option("--desktop-mouse", toggle(self.desktop_mouse_mode));
        option("--play-audio-on-host", toggle(self.play_audio_on_host));
        option("--vsync", toggle(self.enable_vsync));
        option("--clipboard", toggle(self.share_clipboard));
        if let Some(privacy) = privacy {
            option("--privacy", toggle(privacy));
        }
        if let Some(display) = display {
            option("--display-id", display);
        }
        Ok(args)
    }
}

struct CommandOutput {
    stdout: Vec<u8>,
    cancelled: bool,
}

fn run(
    executable: &Path,
    args: &[String],
    initial_input: Option<&str>,
    cancelled: &AtomicBool,
    prompt: Option<impl Fn(Prompt, mpsc::Sender<Answer>) + Send>,
) -> Result<CommandOutput, String> {
    let mut command = Command::new(executable);
    command
        .args(args)
        .env("PIULINK_CLI_CANCEL_ON_STDIN", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("无法打开 PiuLink 客户端服务（{error}）。"))?;
    #[cfg(windows)]
    let job = match Job::attach(&child) {
        Ok(job) => job,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("无法管理串流进程（{error}）。"));
        }
    };
    let mut input = child.stdin.take().expect("child stdin is piped");
    let stdout = child.stdout.take().expect("child stdout is piped");
    let stderr = child.stderr.take().expect("child stderr is piped");
    if let Some(value) = initial_input {
        if writeln!(input, "{value}").is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err("无法将请求交给客户端服务。".into());
        }
    }
    thread::scope(|threads| {
        let (answer_tx, answers) = mpsc::channel();
        let output = threads.spawn(move || match prompt {
            Some(prompt) => dispatch_prompts(stdout, prompt, answer_tx),
            None => drain(stdout),
        });
        let diagnostics = threads.spawn(move || drain(stderr));
        let mut cancel_started = None;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {}
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(error.to_string());
                }
            }
            if cancelled.load(Ordering::Relaxed) && cancel_started.is_none() {
                let _ = writeln!(input, "cancel");
                cancel_started = Some(Instant::now());
            }
            if cancel_started.is_none() {
                while let Ok(answer) = answers.try_recv() {
                    let sent = input.write_all(b"answer ").is_ok()
                        && serde_json::to_writer(&mut input, &answer).is_ok()
                        && input.write_all(b"\n").is_ok();
                    if !sent {
                        break;
                    }
                }
            }
            if cancel_started.is_some_and(|start| start.elapsed() >= Duration::from_secs(20)) {
                let _ = child.kill();
                break child.wait().map_err(|error| error.to_string());
            }
            thread::sleep(Duration::from_millis(40));
        };
        #[cfg(windows)]
        drop(job);
        let status = status?;
        let output = output.join().map_err(|_| "无法读取客户端服务结果。")?;
        let diagnostics = diagnostics.join().map_err(|_| "无法读取客户端服务状态。")?;
        if status.code() == Some(130) || cancel_started.is_some() {
            return Ok(CommandOutput {
                stdout: output,
                cancelled: true,
            });
        }
        if !status.success() {
            let diagnostic = String::from_utf8_lossy(&diagnostics);
            let message = diagnostic
                .lines()
                .filter(|line| !line.trim().is_empty())
                .last();
            return Err(message
                .map(str::to_owned)
                .unwrap_or_else(|| format!("客户端服务退出（{status}）。")));
        }
        Ok(CommandOutput {
            stdout: output,
            cancelled: false,
        })
    })
}

fn dispatch_prompts(
    input: impl Read,
    notify: impl Fn(Prompt, mpsc::Sender<Answer>),
    answer: mpsc::Sender<Answer>,
) -> Vec<u8> {
    let mut input = BufReader::new(input);
    let mut line = Vec::new();
    while let Ok(count) = input.read_until(b'\n', &mut line) {
        if count == 0 {
            break;
        }
        if line.len() <= 256 * 1024 {
            if let Some(body) = line.strip_prefix(b"PIULINK_UI ") {
                if let Ok(prompt) = serde_json::from_slice::<Prompt>(body) {
                    notify(prompt, answer.clone());
                }
            }
        }
        line.zeroize();
    }
    Vec::new()
}

#[cfg(windows)]
struct Job(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Job {
    fn attach(child: &std::process::Child) -> io::Result<Self> {
        use std::{mem::size_of_val, os::windows::io::AsRawHandle, ptr::null};
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        unsafe {
            let handle = CreateJobObjectW(null(), null());
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = Self(handle);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&limits) as u32,
            ) == 0
                || AssignProcessToJobObject(job.0, child.as_raw_handle()) == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

fn drain(mut input: impl Read) -> Vec<u8> {
    const LIMIT: usize = 1024 * 1024;
    let mut output = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => output.extend_from_slice(&buffer[..count.min(LIMIT - output.len())]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_profiles_retain_existing_fields_and_defaults() {
        let device: Device = serde_json::from_str(
            r#"{"id":"f2f1ef35-f9bf-4d2d-a1d5-0945b967c448","name":"客厅","address":"host.local","streamSettings":{"resolution":"1920x1200","framesPerSecond":90}}"#,
        )
        .unwrap();
        assert_eq!(device.target(), "f2f1ef35-f9bf-4d2d-a1d5-0945b967c448");
        let settings = device.stream_settings.unwrap();
        assert_eq!(settings.resolution, "1920x1200");
        assert!(settings.auto_bitrate);
    }

    #[test]
    fn arguments_preserve_names_and_do_not_put_pin_on_the_command_line() {
        let pairing = Action::Pair("desk.local".into(), "5463".into());
        let (args, pin) = pairing.arguments().unwrap();
        assert_eq!(args, ["pair", "desk.local", "--pin-stdin"]);
        assert_eq!(pin, Some("5463"));
        let args = StreamSettings::default()
            .stream_args("desk.local", "A game with spaces", Some("screen-id"), true)
            .unwrap();
        assert_eq!(args[2], "A game with spaces");
        assert_eq!(
            &args[3..11],
            [
                "--resolution",
                "1280x720",
                "--fps",
                "60",
                "--bitrate",
                "20000",
                "--auto-bitrate",
                "balanced"
            ]
        );
        assert_eq!(
            &args[args.len() - 4..],
            ["--privacy", "on", "--display-id", "screen-id"]
        );
    }

    #[test]
    fn native_stream_consumes_only_structured_prompt_lines() {
        let (answers, _) = mpsc::channel();
        let prompts = std::cell::RefCell::new(Vec::new());
        let input = concat!(
            "unstructured player output\r\n",
            "PIULINK_UI {invalid}\r\n",
            "PIULINK_UI {\"id\":17,\"kind\":\"authorize\",\"host\":\"客厅\",",
            "\"fingerprint\":\"1234\",\"status\":\"PasswordRequired\"}\r\n"
        );
        dispatch_prompts(
            input.as_bytes(),
            |prompt, _| {
                prompts
                    .borrow_mut()
                    .push((prompt.id, prompt.kind, prompt.host, prompt.status))
            },
            answers,
        );
        assert_eq!(
            prompts.into_inner(),
            [(
                17,
                "authorize".into(),
                "客厅".into(),
                "PasswordRequired".into()
            )]
        );
    }
}
