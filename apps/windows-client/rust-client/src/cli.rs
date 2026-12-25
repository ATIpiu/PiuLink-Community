use crate::{
    commands::{Action, Answer, Backend, Prompt, Reply, StreamSettings},
    devices::{self, cli as profiles, Endpoint, Invite},
    invite, native_session, settings, stream,
};
use serde::Serialize;
use serde_json::json;
use std::{
    fmt,
    io::{self, BufRead, Write},
    path::PathBuf,
    process::ExitCode,
    str::FromStr,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    Storage::FileSystem::{GetFileType, FILE_TYPE_UNKNOWN},
    System::Console::{
        AttachConsole, GetConsoleMode, GetStdHandle, SetConsoleCtrlHandler, SetStdHandle,
        ATTACH_PARENT_PROCESS, CTRL_BREAK_EVENT, CTRL_C_EVENT, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE,
    },
};
use zeroize::Zeroizing;

const HELP: &str = "PiuLink Client CLI for Windows

    piulink hosts [--json]                   List saved Host profiles
    piulink discover [--json]                Find Hosts on the local network
    piulink save-host <name> --target-stdin [--json]
                                             Save a Host address or invitation from stdin
    piulink remove-host <id> [--json]        Remove a saved Host profile by UUID
    piulink configure-host <id> [options] [--json]
                                             Update a saved Host profile's stream options by UUID
    piulink prefs <show|set|reset> [<host>] [options] [--json]
                                             Inspect, update, or reset default/per-Host stream prefs
    piulink routes [<host>] [--probe-all] [--json]
                                             Inspect candidate routes and optionally probe latency
    piulink parse-invite <url> [--json]      Validate an invitation URL offline (redacted output)
    piulink probe <host> [--json]            Check whether the streaming port responds
    piulink apps <host> [--json]             Read the paired Host's application list
    piulink displays <host> [--json]         Read the paired Host's available displays
    piulink stream <host> <app> [options]    Open a stream and wait for the window to close
    piulink quit <host>                      Close the current Host application
    piulink wake <host> [mac]                Send a Wake-on-LAN packet
    piulink diagnose [--json] [--upload] [--dry-run] [--yes] [--description TEXT]
                                             Inspect anonymized app-only diagnostics (stateless)
    piulink upload-logs [--json] [--dry-run] [--yes] [--description TEXT]
                                             Preview and upload app-only diagnostics with consent
    piulink status [--json]                  Show client version, saved host count, and port config
    piulink doctor [--strict-exit] [--json]  One-shot stateless client health check & findings
    piulink bundle [--with-local-host|--no-local-host] [--out FILE] [--json]
                                             Export one-shot sanitized offline client+host bundle
    piulink tunnel [--json]                  Check local UDP bind and STUN TCP/UDP reachability
    piulink qos-probe [host[:port]] [--json] Run 24-packet real STUN UDP loss & jitter probe
    piulink stream-stats [--json]            Show recent stream/decoder diagnostic events
    piulink hud-log [--lines N] [--json]     Show recent stream HUD telemetry and latest summary
    piulink trace <on|off|status|clear> [--json]
                                             Toggle or clear per-second stream trace logging
    piulink trace-log [--lines N] [--json]   Show recent per-second stream trace records
    piulink logs [--lines N] [--json]        Show recent local client diagnostic events
    piulink version [--json]                 Show client CLI version and platform info
    piulink skill <show|status|install>      Inspect or install the AI diagnostic skill
    piulink mcp                              Run built-in read-only diagnostic MCP server over stdio

    <host> accepts a saved name, profile ID, network address, or quoted Host invitation.
    Stream options override the saved profile for this run (or persist via `piulink prefs set`).
      --resolution WIDTHxHEIGHT   --fps NUMBER   --bitrate KBPS   --display-id ID
      --display-mode windowed|fullscreen|borderless   --codec auto|h264|hevc|av1   --hdr on|off
      --auto-bitrate balanced|stable|quality
      --password PASSWORD   --password-stdin";
const USAGE: &str = "Invalid command or arguments. Run piulink --help.";
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_TARGET_BYTES: usize = 16 * 1024;
static CANCEL: AtomicBool = AtomicBool::new(false);

#[derive(Serialize)]
struct DiscoveredHost<'a> {
    name: &'a str,
    address: &'a str,
}

#[derive(Debug)]
enum Error {
    Usage(String),
    Operation(String),
    Cancelled,
}

impl From<String> for Error {
    fn from(error: String) -> Self {
        Self::Operation(error)
    }
}

impl From<profiles::Error> for Error {
    fn from(error: profiles::Error) -> Self {
        match error {
            profiles::Error::Usage(message) => Self::Usage(message),
            profiles::Error::Operation(message) => Self::Operation(message),
        }
    }
}

unsafe extern "system" fn console_event(event: u32) -> i32 {
    if matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        CANCEL.store(true, Ordering::Release);
        1
    } else {
        0
    }
}

pub(crate) fn attach_parent_console_preserving_stdio() {
    let std_ids = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];
    let saved: [_; 3] = std_ids.map(|id| {
        let handle = unsafe { GetStdHandle(id) };
        let valid = !handle.is_null() && handle != INVALID_HANDLE_VALUE;
        let redirected = valid && unsafe { GetFileType(handle) } != FILE_TYPE_UNKNOWN;
        (id, handle, redirected)
    });
    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } != 0 {
        for (id, handle, redirected) in saved {
            if redirected {
                unsafe {
                    SetStdHandle(id, handle);
                }
            }
        }
    }
}

pub(crate) fn run() -> ExitCode {
    run_with_skip(1)
}

pub(crate) fn run_with_skip(skip: usize) -> ExitCode {
    unsafe { SetConsoleCtrlHandler(Some(console_event), 1) };
    let args = std::env::args_os()
        .skip(skip)
        .map(|arg| arg.into_string().map_err(|_| Error::Usage(USAGE.into())))
        .collect::<Result<Vec<_>, _>>();
    let json_output = args
        .as_ref()
        .is_ok_and(|list| list.iter().any(|a| a == "--json"));
    let code = match args.and_then(|args| execute(&args, &CANCEL)) {
        _ if CANCEL.load(Ordering::Acquire) => 130,
        Ok(code) => code,
        Err(Error::Cancelled) => 130,
        Err(Error::Usage(message)) => {
            eprintln!("{message}");
            64
        }
        Err(Error::Operation(message)) => {
            if json_output {
                let _ = print_json(&json!({ "error": message }));
            } else {
                eprintln!("{message}");
            }
            1
        }
    };
    unsafe { SetConsoleCtrlHandler(Some(console_event), 0) };
    ExitCode::from(code)
}

fn execute(args: &[String], cancel: &AtomicBool) -> Result<u8, Error> {
    if args.first().is_some_and(|first| first == "--json") {
        return Err(Error::Usage(USAGE.into()));
    }
    let mut command: Vec<_> = args.iter().map(String::as_str).collect();
    let before_len = command.len();
    command.retain(|&arg| arg != "--json");
    let json_output = command.len() != before_len;
    match command.as_slice() {
        [] | ["-h" | "--help" | "help"] if !json_output => outln(format_args!("{HELP}"))?,
        ["trace", mode] => handle_trace_command(mode, json_output)?,
        ["trace"] => handle_trace_command("status", json_output)?,
        ["trace-log", options @ ..] => trace_log_cmd(options, json_output)?,
        ["hosts"] => {
            let items = profiles::hosts()?;
            print_list(&items, json_output, "No saved Hosts.", |host| {
                outln(format_args!("{}\t{}\t{}", host.name, host.address, host.id,))
            })?;
        }
        ["discover"] => match Backend::call(Action::Discover, cancel, |_, _| {})? {
            Reply::Discovered(devices) => {
                let items: Vec<_> = devices
                    .iter()
                    .map(|host| DiscoveredHost {
                        name: &host.name,
                        address: &host.address,
                    })
                    .collect();
                print_list(&items, json_output, "No Hosts discovered.", |host| {
                    outln(format_args!("{}\t{}", host.name, host.address,))
                })?;
            }
            Reply::Cancelled => return Err(Error::Cancelled),
            _ => {
                return Err(Error::Operation(
                    "Host discovery returned an invalid result.".into(),
                ))
            }
        },
        ["save-host", name, "--target-stdin"] => {
            save_host(name, json_output, cancel)?;
        }
        ["remove-host", id] => {
            let id = profile_id(id)?;
            profiles::remove(id, cancel)?;
            if json_output {
                print_json(&json!({"removed": id.to_string()}))?;
            } else {
                outln(format_args!("Removed saved Host {id}."))?;
            }
        }
        ["configure-host", id, options @ ..] => {
            let id = profile_id(id)?;
            let current = profiles::configure(id, cancel, |saved| {
                let settings = saved.stream_settings.clone().unwrap_or_default();
                let display = saved.display_id.clone();
                let (settings, display, _, _, _) = stream_options(settings, display, options)?;
                Ok((settings, display))
            })?;
            let payload = json!({
                "id": id.to_string(),
                "name": current.name,
                "address": current.address,
                "displayId": current.display_id,
                "streamSettings": current.stream_settings,
            });
            if json_output {
                print_json(&payload)?;
            } else {
                outln(format_args!("Updated saved Host {} ({id}).", current.name))?;
            }
        }
        ["prefs", options @ ..] => {
            prefs_cmd(options, json_output, cancel)?;
        }
        ["routes", options @ ..] => {
            routes_cmd(options, json_output, cancel)?;
        }
        ["parse-invite", options @ ..] => {
            return parse_invite_cmd(options, json_output);
        }
        ["probe", target] => return probe(profiles::target(target)?, json_output, cancel),
        ["apps", target] => {
            let (address, _route) = resolve(profiles::target(target)?, cancel)?;
            let items: Vec<_> = native_session::apps(&address, cancel)?
                .into_iter()
                .map(|app| app.name)
                .collect();
            print_list(&items, json_output, "No applications published.", |name| {
                outln(format_args!("{name}"))
            })?;
        }
        ["displays", target] => {
            let (address, route) = resolve(profiles::target(target)?, cancel)?;
            let forwarded = route.as_ref().and_then(invite::Route::forwarded_companion_port);
            let inventory = stream::display_inventory(&address, forwarded, cancel)?;
            if json_output {
                print_json(&inventory.cli_json())?;
            } else {
                for display in inventory.displays {
                    let kind = if display.is_virtual {
                        "virtual"
                    } else {
                        "physical"
                    };
                    outln(format_args!(
                        "{}\t{kind}\t{}",
                        display.name, display.device_id
                    ))?;
                }
            }
        }
        ["stream", target, app, options @ ..] if !json_output => {
            play(profiles::target(target)?, app, options, cancel)?;
        }
        ["quit", target] if !json_output => {
            let (address, _route) = resolve(profiles::target(target)?, cancel)?;
            native_session::quit(&address, cancel)?;
            outln(format_args!("Host application closed."))?;
        }
        ["wake", target, options @ ..] if !json_output && options.len() <= 1 => {
            profiles::wake(profiles::target(target)?, options.first().copied(), cancel)?;
            outln(format_args!("Wake-on-LAN packet sent."))?;
        }
        ["diagnose", options @ ..] => {
            return diagnose(options, json_output, cancel);
        }
        ["upload-logs", options @ ..] => {
            return upload_logs(options, json_output);
        }
        ["version"] => {
            version_cmd(json_output)?;
        }
        ["status"] => {
            status_cmd(json_output)?;
        }
        ["doctor", options @ ..] => {
            return doctor_cmd(options, json_output);
        }
        ["bundle", options @ ..] => {
            bundle_cmd(options, json_output)?;
        }
        ["mcp"] => {
            crate::mcp::run_stdio_server(cancel).map_err(Error::Operation)?;
        }
        ["tunnel"] => {
            return tunnel_cmd(json_output);
        }
        ["qos-probe", options @ ..] => {
            return qos_probe_cmd(options, json_output);
        }
        ["stream-stats"] => {
            stream_stats_cmd(json_output)?;
        }
        ["hud-log", options @ ..] => {
            hud_log_cmd(options, json_output)?;
        }
        ["logs", options @ ..] => {
            logs_cmd(options, json_output)?;
        }
        ["skill", options @ ..] => {
            return skill_cmd(options, json_output);
        }
        _ => return Err(Error::Usage(USAGE.into())),
    }
    Ok(0)
}

fn profile_id(input: &str) -> Result<Uuid, Error> {
    input.trim().parse().map_err(|_| Error::Usage(USAGE.into()))
}

fn resolve(
    target: profiles::Target,
    cancel: &AtomicBool,
) -> Result<(String, Option<invite::Route>), Error> {
    devices::resolve_metadata(target.metadata, cancel).map_err(Into::into)
}

fn save_host(name: &str, json_output: bool, cancel: &AtomicBool) -> Result<(), Error> {
    if name.encode_utf16().count() > 128 {
        return Err(Error::Usage(
            "Supply a device name between 1 and 128 characters.".into(),
        ));
    }
    let name = devices::validate_name(name).map_err(Error::Usage)?;
    let target = protected_line(MAX_TARGET_BYTES, cancel)?
        .ok_or_else(|| Error::Usage("Supply a device address on standard input.".into()))?;
    let result = if target.contains("://") {
        Invite::parse(&target).map_err(Error::Usage)?;
        let route = invite::resolve(&target, "", cancel)?;
        devices::save_invite_route(name, &target, &route, cancel)
    } else {
        Endpoint::parse(&target).map_err(Error::Usage)?;
        devices::save(name, &target, cancel).map_err(devices::SaveError::message)
    };
    match result {
        Ok(Reply::Saved(device)) => {
            if json_output {
                print_json(&json!({
                    "id": device.id,
                    "name": device.name,
                    "address": device.address,
                }))
            } else {
                outln(format_args!(
                    "Saved Host {} ({}) [{}]",
                    device.name,
                    device.address,
                    device.id.as_deref().unwrap_or("")
                ))
            }
        }
        Ok(Reply::Cancelled) => Err(Error::Cancelled),
        Err(error) if error == devices::DUPLICATE_ADDRESS => Err(Error::Usage(error)),
        Err(error) => Err(Error::Operation(error)),
        _ => Err(Error::Operation(
            "Saving the Host returned an invalid result.".into(),
        )),
    }
}

fn probe(target: profiles::Target, json_output: bool, cancel: &AtomicBool) -> Result<u8, Error> {
    let (address, _route) = resolve(target, cancel)?;
    let endpoint = Endpoint::parse(&address)?;
    let (latency, detail) = match native_session::probe_port(&address, PROBE_TIMEOUT) {
        Ok(elapsed) => {
            let millis = (elapsed.as_secs_f64() * 1000.0).round().max(1.0);
            (
                Some(timespan(elapsed)),
                format!("Sunshine control port responded in {millis:.0} ms."),
            )
        }
        Err(error) => (
            None,
            format!(
                "Could not reach {}:{}: {error}",
                endpoint.host, endpoint.port
            ),
        ),
    };
    if cancel.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    let reachable = latency.is_some();
    if json_output {
        print_json(&json!({
            "isReachable": reachable,
            "latency": latency,
            "detail": detail,
            "error": null,
        }))?;
    } else {
        outln(format_args!("{detail}"))?;
    }
    Ok(if reachable { 0 } else { 2 })
}

fn timespan(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let text = format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    let fractional_ticks = duration.subsec_nanos() / 100;
    if fractional_ticks == 0 {
        text
    } else {
        format!("{text}.{fractional_ticks:07}")
    }
}

fn protected_line(limit: usize, cancel: &AtomicBool) -> Result<Option<Zeroizing<String>>, Error> {
    let (send, receive) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let stdin = io::stdin();
        let _ = send.send(read_protected_line(stdin.lock(), limit));
    });
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        match receive.recv_timeout(Duration::from_millis(50)) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(Error::Operation("Could not read standard input.".into()));
            }
        }
    }
}

fn read_protected_line(
    input: impl BufRead,
    limit: usize,
) -> Result<Option<Zeroizing<String>>, Error> {
    let mut bytes = Zeroizing::new(Vec::new());
    input
        .take((limit + 3) as u64)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| Error::Operation("Could not read standard input.".into()))?;
    if bytes.is_empty() {
        return Ok(None);
    }
    let line = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.len() > limit {
        return Err(Error::Usage("The standard input value is too long.".into()));
    }
    let line = std::str::from_utf8(line)
        .map_err(|_| Error::Usage("The standard input value must be UTF-8.".into()))?;
    Ok(Some(Zeroizing::new(line.to_owned())))
}

fn play(
    target: profiles::Target,
    app: &str,
    options: &[&str],
    cancel: &AtomicBool,
) -> Result<(), Error> {
    let app = app.trim();
    if app.is_empty()
        || app.starts_with('-')
        || app.contains(['\0', '\r', '\n'])
        || app.len() > 1024
    {
        return Err(Error::Usage(
            "Supply an application name from piulink apps <host>.".into(),
        ));
    }
    let saved = target.device.as_ref();
    let profile = saved
        .and_then(|device| device.id.as_deref())
        .and_then(|id| id.parse::<Uuid>().ok());
    let label = saved.map(|device| device.name.clone());
    let settings = saved
        .and_then(|device| device.stream_settings.clone())
        .unwrap_or_default();
    let display = saved.and_then(|device| device.display_id.clone());
    let (settings, display, privacy, cli_password, password_stdin) =
        stream_options(settings, display, options).map_err(Error::Usage)?;
    if cli_password.is_some() && password_stdin {
        return Err(Error::Usage(
            "Use either --password or --password-stdin, not both.".into(),
        ));
    }
    let password = if password_stdin {
        let line = read_protected_line(io::stdin().lock(), 128)?
            .ok_or_else(|| Error::Usage("No password provided on stdin.".into()))?;
        if line.is_empty() {
            return Err(Error::Usage("Password from stdin cannot be empty.".into()));
        }
        Some(line)
    } else {
        cli_password
    };
    let route = if let Some(profile) = profile {
        devices::routes::resolve_for_stream(&profile.to_string(), cancel)?
    } else {
        let (address, tunnel) = resolve(target, cancel)?;
        devices::routes::StreamRoute {
            address,
            tunnel,
            expected_host: None,
            paired_peer: None,
            route_id: None,
        }
    };
    let address = &route.address;
    let one_time_requested = AtomicBool::new(false);
    let password_sent = AtomicBool::new(false);
    eprintln!("Streaming {app} from {address}. Close the window or press Ctrl+C to disconnect.");
    match stream::run(
        stream::StreamRequest {
            address,
            app,
            app_id: None,
            display: display.as_deref(),
            settings: &settings,
            privacy,
            label: label.as_deref(),
            unlock_profile: profile,
            invite: route.tunnel.as_ref().map(stream::InviteAccess::from_route),
            auto_reconnect: false,
            report_route_failure: false,
            reconnect_to: None,
            expected_host: route.expected_host,
            paired_route: route.paired_peer.as_ref(),
            reconfigure: None,
            reconfigure_app_id: None,
            on_progress: &|_| {},
            on_frame: &|app, host| {
                if let Some(profile) = profile {
                    let _ =
                        crate::devices::record_activity(profile, route.route_id, host, app, cancel);
                }
            },
        },
        cancel,
        |prompt, sender| {
            terminal_answer(
                prompt,
                sender,
                &one_time_requested,
                password.as_ref().map(|p| p.as_str()),
                &password_sent,
            )
        },
    )? {
        Reply::StreamClosed => Ok(()),
        Reply::Cancelled => Err(Error::Cancelled),
        _ => Err(Error::Operation(
            "Streaming returned an invalid result.".into(),
        )),
    }
}

fn normalize_fingerprint(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn fingerprint_matches_expected(expected: &str, actual: &str) -> bool {
    let exp = normalize_fingerprint(expected);
    let got = normalize_fingerprint(actual);
    exp.len() == 64 && got.len() == 64 && got == exp
}

fn terminal_answer(
    prompt: Prompt,
    sender: mpsc::Sender<Answer>,
    one_time_requested: &AtomicBool,
    password: Option<&str>,
    password_sent: &AtomicBool,
) {
    let mut answer_password = None;
    let decision = match prompt.kind.as_str() {
        "compare" => {
            let got = normalize_fingerprint(&prompt.fingerprint);
            if std::env::var("PIULINK_CLI_TRUST_FINGERPRINT")
                .ok()
                .is_some_and(|expected| fingerprint_matches_expected(&expected, &got))
            {
                eprintln!("Verified Host fingerprint via PIULINK_CLI_TRUST_FINGERPRINT ({got}).");
                "approve"
            } else {
                eprintln!("Verify this Host's identity in the PiuLink app before streaming from the command line. (got={got})");
                "cancel"
            }
        }
        "authorize" => {
            if prompt.status.starts_with("PasswordRejected") {
                eprintln!("Host rejected the provided password.");
                "cancel"
            } else if let Some(pwd) = password {
                if (prompt.status == "Waiting" || prompt.status == "PasswordRequired")
                    && !password_sent.swap(true, Ordering::AcqRel)
                {
                    eprintln!("Submitting password to Host.");
                    answer_password = Some(pwd.to_owned());
                    "password"
                } else {
                    "cancel"
                }
            } else if prompt.status == "Waiting" {
                // Waiting for Host authorization decision — do not cancel prematurely.
                return;
            } else if prompt.status == "PasswordRequired"
                && !one_time_requested.swap(true, Ordering::AcqRel)
            {
                eprintln!("Requesting one-time approval on the Host.");
                "once"
            } else {
                "cancel"
            }
        }
        "clipboard" => "clipboard",
        _ => "cancel",
    };
    let _ = sender.send(Answer {
        id: prompt.id,
        decision,
        password: answer_password,
        sequence: None,
        text: None,
        applied: false,
    });
}

fn stream_options(
    mut settings: StreamSettings,
    mut display: Option<String>,
    options: &[&str],
) -> Result<(StreamSettings, Option<String>, bool, Option<Zeroizing<String>>, bool), String> {
    let mut privacy = false;
    let mut password: Option<Zeroizing<String>> = None;
    let mut password_stdin = false;
    let mut i = 0;
    while i < options.len() {
        let option = options[i];
        if option == "--password-stdin" {
            password_stdin = true;
            i += 1;
            continue;
        }
        let Some(&value) = options.get(i + 1) else {
            return Err("Every stream option requires a value. Run piulink --help.".into());
        };
        i += 2;
        match option {
            "--resolution" => settings.resolution = value.into(),
            "--fps" => settings.frames_per_second = number(value, option)?,
            "--bitrate" => {
                settings.bitrate_kbps = number(value, option)?;
                settings.auto_bitrate = false;
            }
            "--auto-bitrate" => {
                settings.auto_bitrate = true;
                settings.auto_bitrate_preference = value.into();
            }
            "--display-id" if !value.trim().is_empty() && !value.starts_with('-') => {
                display = Some(value.into());
            }
            "--display-mode" => settings.display_mode = value.into(),
            "--codec" => settings.video_codec = value.into(),
            "--hdr" => settings.enable_hdr = toggle(value)?,
            "--desktop-mouse" => settings.desktop_mouse_mode = toggle(value)?,
            "--audio" => settings.audio_configuration = value.into(),
            "--play-audio-on-host" => settings.play_audio_on_host = toggle(value)?,
            "--vsync" => settings.enable_vsync = toggle(value)?,
            "--clipboard" => settings.share_clipboard = toggle(value)?,
            "--privacy" => privacy = toggle(value)?,
            "--password" => {
                if !(1..=128).contains(&value.encode_utf16().count()) {
                    return Err("Password must be 1 to 128 UTF-16 code units.".into());
                }
                password = Some(Zeroizing::new(value.into()));
            }
            _ => {
                return Err(format!(
                    "Invalid stream option or value: {option}. Run piulink --help."
                ))
            }
        }
    }
    devices::validate_settings(&settings)?;
    settings.extras.validate()?;
    Ok((settings, display, privacy, password, password_stdin))
}

fn toggle(value: &str) -> Result<bool, String> {
    match value {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("Toggle values must be on or off.".into()),
    }
}

fn number<T: FromStr>(value: &str, option: &str) -> Result<T, String> {
    if value.bytes().all(|byte| byte.is_ascii_digit()) {
        if let Ok(number) = value.parse() {
            return Ok(number);
        }
    }
    Err(format!("{option} requires a whole number."))
}

fn print_list<T: Serialize>(
    items: &[T],
    json_output: bool,
    empty: &str,
    line: impl Fn(&T) -> Result<(), Error>,
) -> Result<(), Error> {
    if json_output {
        print_json(items)
    } else if items.is_empty() {
        outln(format_args!("{empty}"))
    } else {
        items.iter().try_for_each(line)
    }
}

fn print_json(value: &(impl Serialize + ?Sized)) -> Result<(), Error> {
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, value)
        .map_err(|error| Error::Operation(format!("Could not write JSON output ({error}).")))?;
    writeln!(stdout).map_err(output_error)
}

fn outln(args: fmt::Arguments<'_>) -> Result<(), Error> {
    writeln!(io::stdout().lock(), "{args}").map_err(output_error)
}

fn output_error(error: io::Error) -> Error {
    Error::Operation(format!("Could not write output ({error})."))
}

struct DiagFlags<'a> {
    json: bool,
    upload: bool,
    dry_run: bool,
    yes: bool,
    description: &'a str,
}

fn parse_diag_flags<'a>(
    options: &[&'a str],
    trailing_json: bool,
    allow_upload_flag: bool,
) -> Result<DiagFlags<'a>, Error> {
    let mut flags = DiagFlags {
        json: trailing_json,
        upload: !allow_upload_flag,
        dry_run: false,
        yes: false,
        description: "",
    };
    let mut i = 0;
    while i < options.len() {
        match options[i] {
            "--json" => flags.json = true,
            "--upload" if allow_upload_flag => flags.upload = true,
            "--dry-run" => flags.dry_run = true,
            "--yes" | "-y" => flags.yes = true,
            "--description" | "-d" => {
                i += 1;
                let Some(val) = options.get(i) else {
                    return Err(Error::Usage(
                        "Option --description requires a value.".into(),
                    ));
                };
                flags.description = val;
            }
            other => {
                return Err(Error::Usage(format!(
                    "Invalid option {other}. Run piulink --help."
                )));
            }
        }
        i += 1;
    }
    Ok(flags)
}

fn is_stdin_tty() -> bool {
    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if handle.is_null() {
        return false;
    }
    let mut mode = 0u32;
    unsafe { GetConsoleMode(handle, &mut mode) != 0 }
}

fn confirm_log_upload(preview_json: &str, assume_yes: bool) -> Result<bool, Error> {
    let mut err = io::stderr().lock();
    writeln!(
        err,
        "The upload includes app metadata, allowlisted events and your description. Review your description for private information."
    )
    .map_err(output_error)?;
    writeln!(err, "--- Sanitized Diagnostic Payload Preview ---").map_err(output_error)?;
    writeln!(err, "{preview_json}").map_err(output_error)?;
    writeln!(err, "--------------------------------------------").map_err(output_error)?;
    if assume_yes {
        return Ok(true);
    }
    if !is_stdin_tty() {
        return Err(Error::Operation(
            "User confirmation required before uploading diagnostic logs. Show the sanitized preview above to the user first, then confirm interactively or pass --yes after explicit user approval.".into(),
        ));
    }
    write!(
        err,
        "Allow uploading this app-only anonymized diagnostic log (no personal privacy data)? [y/N]: "
    )
    .map_err(output_error)?;
    err.flush().map_err(output_error)?;
    drop(err);
    let mut reply = String::new();
    io::stdin()
        .read_line(&mut reply)
        .map_err(|_| Error::Operation("Could not read confirmation input.".into()))?;
    Ok(matches!(
        reply.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

fn exe_path() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("piulink.exe"))
}

fn diagnose(options: &[&str], trailing_json: bool, cancel: &AtomicBool) -> Result<u8, Error> {
    let flags = parse_diag_flags(options, trailing_json, true)?;
    let exe = exe_path();
    let version = settings::installed_version_label(&exe);
    let env = settings::diagnostic_env_summary();
    let saved_count = profiles::hosts().map(|list| list.len()).unwrap_or(0);
    let custom_port = crate::devices::custom_port();
    let events = settings::diagnostic_events_json();
    let local_host = match settings::query_local_access_summary(&exe, cancel) {
        settings::LocalHostPoll::Ready(summary) => json!({
            "installed": summary.installed,
            "ready": summary.ready,
            "enabled": summary.enabled,
            "hasPhysicalDisplay": summary.has_physical_display,
            "displayReady": summary.display_ready,
            "vddInstalled": summary.vdd_installed,
        }),
        settings::LocalHostPoll::Offline(summary) => json!({
            "installed": summary.installed,
            "ready": false,
            "enabled": false,
            "hasPhysicalDisplay": false,
            "displayReady": false,
            "vddInstalled": false,
        }),
        settings::LocalHostPoll::TransientBusy => json!({
            "installed": settings::local_host_installed(&exe),
            "ready": false,
            "enabled": false,
            "hasPhysicalDisplay": false,
            "displayReady": false,
            "vddInstalled": false,
        }),
    };
    let report = json!({
        "schema": 1,
        "scope": "app-only",
        "version": version,
        "env": env,
        "savedHostCount": saved_count,
        "customPort": custom_port,
        "localHost": local_host,
        "recentEvents": events,
    });
    if flags.json {
        if !flags.upload && !flags.dry_run { print_json(&report)?; }
    } else {
        outln(format_args!("=== PiuLink Client App-Only Diagnostics ==="))?;
        outln(format_args!("Version: {} | {}", report["version"].as_str().unwrap_or(""), env))?;
        outln(format_args!(
            "Saved hosts: {saved_count} | Custom port: {}",
            custom_port.map_or_else(|| "default (48989)".to_string(), |p| p.to_string())
        ))?;
        outln(format_args!(
            "Local Host: installed={} ready={} inviteEnabled={}",
            report["localHost"]["installed"],
            report["localHost"]["ready"],
            report["localHost"]["enabled"]
        ))?;
        outln(format_args!("Recent sanitized events: {}", events.len()))?;
    }
    if flags.upload || flags.dry_run {
        return execute_consent_upload(&exe, flags.description, flags.yes, flags.dry_run, flags.json, Some(&report));
    }
    Ok(0)
}

fn upload_logs(options: &[&str], trailing_json: bool) -> Result<u8, Error> {
    let flags = parse_diag_flags(options, trailing_json, false)?;
    execute_consent_upload(&exe_path(), flags.description, flags.yes, flags.dry_run, flags.json, None)
}

fn execute_consent_upload(
    exe: &PathBuf,
    description: &str,
    assume_yes: bool,
    dry_run: bool,
    json_output: bool,
    report: Option<&serde_json::Value>,
) -> Result<u8, Error> {
    let write_result = |mut result: serde_json::Value| {
        if let Some(report) = report { result["report"] = report.clone(); }
        print_json(&result)
    };
    let preview = settings::preview_diagnostics_json(exe, description)?;
    if dry_run {
        if json_output {
            let payload: serde_json::Value = serde_json::from_str(&preview)
                .map_err(|e| Error::Operation(format!("Could not parse diagnostic preview ({e}).")))?;
            write_result(json!({
                "dryRun": true,
                "scope": "app-only",
                "privacyGuarantee": "Includes app metadata, allowlisted events and the description you provided. Review the description for private information before uploading.",
                "payload": payload,
            }))?;
        } else {
            outln(format_args!("Local preview. Review the description before uploading."))?;
            outln(format_args!("{preview}"))?;
        }
        return Ok(0);
    }
    let confirmed = match confirm_log_upload(&preview, assume_yes) {
        Ok(value) => value,
        Err(Error::Operation(msg)) if !assume_yes && !is_stdin_tty() => {
            eprintln!("{msg}");
            return Ok(2);
        }
        Err(err) => return Err(err),
    };
    if !confirmed {
        eprintln!("Diagnostic upload cancelled by user.");
        if json_output {
            write_result(json!({ "uploaded": false, "cancelled": true }))?;
        }
        return Ok(0);
    }
    let receipt = settings::upload_diagnostics(&preview)?;
    if json_output {
        write_result(json!({ "uploaded": true, "receipt": receipt }))?;
    } else {
        outln(format_args!("Uploaded app-only diagnostic report. Receipt ID: {receipt}"))?;
    }
    Ok(0)
}

const EMBEDDED_DIAGNOSE_SKILL: &str = include_str!("../../../../skills/piulink-diagnose/SKILL.md");
const EMBEDDED_DIAGNOSE_SKILL_FILES: &[(&str, &str)] = &[
    (
        "SKILL.md",
        include_str!("../../../../skills/piulink-diagnose/SKILL.md"),
    ),
    (
        "references/windows-playbook.md",
        include_str!("../../../../skills/piulink-diagnose/references/windows-playbook.md"),
    ),
    (
        "references/linux-macos-mobile.md",
        include_str!("../../../../skills/piulink-diagnose/references/linux-macos-mobile.md"),
    ),
    (
        "references/metrics-and-thresholds.md",
        include_str!("../../../../skills/piulink-diagnose/references/metrics-and-thresholds.md"),
    ),
];

fn version_cmd(json_output: bool) -> Result<(), Error> {
    let exe = exe_path();
    let version = settings::installed_version_label(&exe);
    if json_output {
        print_json(&json!({
            "name": "piulink",
            "version": version,
            "platform": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
        }))
    } else {
        outln(format_args!(
            "piulink {} ({}/{})",
            version,
            std::env::consts::OS,
            std::env::consts::ARCH
        ))
    }
}

fn status_cmd(json_output: bool) -> Result<(), Error> {
    let exe = exe_path();
    let version = settings::installed_version_label(&exe);
    let env = settings::diagnostic_env_summary();
    let saved_count = profiles::hosts().map(|list| list.len()).unwrap_or(0);
    let custom_port = crate::devices::custom_port();
    if json_output {
        print_json(&json!({
            "version": version,
            "env": env,
            "savedHostCount": saved_count,
            "customPort": custom_port,
        }))
    } else {
        outln(format_args!(
            "Version: {} | Saved hosts: {} | Custom port: {}",
            version,
            saved_count,
            custom_port.map_or_else(|| "default (48989)".to_string(), |p| p.to_string())
        ))
    }
}

fn tunnel_cmd(json_output: bool) -> Result<u8, Error> {
    let udp_port = std::net::UdpSocket::bind("0.0.0.0:0")
        .ok()
        .and_then(|s| s.local_addr().ok())
        .map(|a| a.port());
    let udp_ok = udp_port.is_some();

    let start = std::time::Instant::now();
    let stun_ok = std::net::ToSocketAddrs::to_socket_addrs(&("stun.l.google.com", 19302))
        .ok()
        .and_then(|mut addrs| addrs.next())
        .is_some_and(|addr| {
            std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(3)).is_ok()
        });
    let rtt_ms = if stun_ok {
        Some(start.elapsed().as_millis() as u64)
    } else {
        None
    };
    let stun_udp = if udp_ok {
        settings::quick_stun_udp_ping()
    } else {
        None
    };
    let stun_udp_ok = stun_udp.is_some();
    let stun_udp_target = stun_udp.as_ref().map(|(t, _)| t.as_str());
    let stun_udp_rtt_ms = stun_udp.as_ref().map(|(_, ms)| *ms);

    if json_output {
        print_json(&json!({
            "udpSocketBindOk": udp_ok,
            "ephemeralUdpPort": udp_port,
            "stunUdpProbeOk": stun_udp_ok,
            "stunUdpTarget": stun_udp_target,
            "stunUdpRttMs": stun_udp_rtt_ms,
            "stunTcpProbeOk": stun_ok,
            "stunRttMs": rtt_ms,
        }))?;
    } else {
        outln(format_args!(
            "UDP bind: {}",
            udp_port.map_or_else(|| "FAILED".to_string(), |p| format!("OK (port {p})"))
        ))?;
        outln(format_args!(
            "STUN UDP Binding probe: {}",
            stun_udp.as_ref().map_or_else(
                || "UNREACHABLE (run `piulink qos-probe` for loss/jitter detail)".to_string(),
                |(t, ms)| format!("OK ({t} in {ms} ms)"),
            )
        ))?;
        outln(format_args!(
            "STUN TCP fallback probe: {}",
            rtt_ms.map_or_else(|| "UNREACHABLE".to_string(), |ms| format!("OK ({ms} ms)"))
        ))?;
    }
    Ok(if udp_ok { 0 } else { 2 })
}

fn qos_probe_cmd(options: &[&str], json_output: bool) -> Result<u8, Error> {
    if options.len() > 1 {
        return Err(Error::Usage(
            "Usage: piulink qos-probe [host[:port]] [--json]".into(),
        ));
    }
    let custom_target = options.first().copied();
    let report = settings::run_udp_qos_probe_report(custom_target).map_err(Error::Usage)?;
    let ok = report.udp_socket_bind_ok && report.reachable;
    if json_output {
        print_json(&report)?;
    } else {
        let target_label = report.target.as_deref().unwrap_or("default STUN pool");
        outln(format_args!("UDP QoS ({target_label}): {}", report.verdict))?;
        if let (Some(base), Some(burst)) = (&report.baseline, &report.burst) {
            outln(format_args!(
                "  Baseline: {}/{} recv (loss {}%, avg {}ms, jitter {}ms) | Burst: {}/{} recv (loss {}%, avg {}ms, jitter {}ms)",
                base.received,
                base.sent,
                base.loss_pct,
                base.avg_rtt_ms,
                base.jitter_ms,
                burst.received,
                burst.sent,
                burst.loss_pct,
                burst.avg_rtt_ms,
                burst.jitter_ms,
            ))?;
        }
    }
    Ok(if ok { 0 } else { 2 })
}

fn stream_stats_cmd(json_output: bool) -> Result<(), Error> {
    let stream_events = filter_stream_events(&settings::diagnostic_events_json(), 20);
    if json_output {
        print_json(&json!({
            "count": stream_events.len(),
            "streamEvents": stream_events,
        }))
    } else if stream_events.is_empty() {
        outln(format_args!("No recent stream quality events recorded."))
    } else {
        for ev in stream_events {
            outln(format_args!("{ev}"))?;
        }
        Ok(())
    }
}

fn filter_stream_events(all: &[serde_json::Value], max_count: usize) -> Vec<serde_json::Value> {
    all.iter()
        .filter(|ev| {
            let s = ev.to_string().to_ascii_lowercase();
            s.contains("stream") || s.contains("decode") || s.contains("fps") || s.contains("bitrate")
        })
        .rev()
        .take(max_count)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

fn filter_error_warn_events(all: &[serde_json::Value], max_count: usize) -> Vec<serde_json::Value> {
    all.iter()
        .filter(|ev| {
            ev.get("level")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|level| {
                    matches!(
                        level.to_ascii_lowercase().as_str(),
                        "error" | "err" | "warn" | "warning"
                    )
                })
        })
        .rev()
        .take(max_count)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

fn client_local_data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| {
        PathBuf::from(base)
            .join("ATIPiu Labs")
            .join("PiuLink Client")
    })
}

fn hud_log_path() -> Option<PathBuf> {
    client_local_data_dir().map(|base| base.join("logs").join("stream-hud.jsonl"))
}

struct HudLogData {
    exists: bool,
    records: Vec<serde_json::Value>,
    latest: Option<serde_json::Value>,
}

fn hud_latest_summary(record: &serde_json::Value) -> serde_json::Value {
    let mut summary = json!({
        "width": record.get("width").cloned().unwrap_or(serde_json::Value::Null),
        "height": record.get("height").cloned().unwrap_or(serde_json::Value::Null),
        "codec": record.get("codec").cloned().unwrap_or(serde_json::Value::Null),
        "received_fps": record.get("received_fps").cloned().unwrap_or(serde_json::Value::Null),
        "rendered_fps": record.get("rendered_fps").cloned().unwrap_or(serde_json::Value::Null),
        "bitrate_mbps": record.get("bitrate_mbps").cloned().unwrap_or(serde_json::Value::Null),
        "rtt_ms": record.get("rtt_ms").cloned().unwrap_or(serde_json::Value::Null),
        "host_encode_ms": record.get("host_encode_ms").cloned().unwrap_or(serde_json::Value::Null),
        "avg_decode_ms": record.get("avg_decode_ms").cloned().unwrap_or(serde_json::Value::Null),
        "queue_render_ms": record.get("queue_render_ms").cloned().unwrap_or(serde_json::Value::Null),
    });
    if let Some(ts_ms) = record.get("ts_ms") {
        summary["ts_ms"] = ts_ms.clone();
    }
    summary
}

fn read_hud_log_file(path: &std::path::Path, max_lines: usize) -> HudLogData {
    let mut file = match std::fs::OpenOptions::new()
        .read(true)
        .open(path)
    {
        Ok(file) => file,
        Err(_) => {
            return HudLogData {
                exists: false,
                records: Vec::new(),
                latest: None,
            };
        }
    };
    let file_len = match file.metadata() {
        Ok(meta) => meta.len(),
        Err(_) => {
            return HudLogData {
                exists: false,
                records: Vec::new(),
                latest: None,
            };
        }
    };
    if max_lines == 0 || file_len == 0 {
        return HudLogData {
            exists: true,
            records: Vec::new(),
            latest: None,
        };
    }

    use std::io::{Read as _, Seek as _, SeekFrom};
    const MAX_HUD_TAIL_BYTES: u64 = 4 * 1024 * 1024;
    let mut window = (max_lines.saturating_mul(1024)).clamp(64 * 1024, MAX_HUD_TAIL_BYTES as usize) as u64;
    let content = loop {
        let offset = file_len.saturating_sub(window);
        if file.seek(SeekFrom::Start(offset)).is_err() {
            return HudLogData {
                exists: true,
                records: Vec::new(),
                latest: None,
            };
        }
        let read_len = (file_len - offset) as usize;
        let mut buf = Vec::with_capacity(read_len);
        if (&mut file).take(read_len as u64).read_to_end(&mut buf).is_err() {
            return HudLogData {
                exists: true,
                records: Vec::new(),
                latest: None,
            };
        }
        let slice = if offset > 0 {
            match buf.iter().position(|&b| b == b'\n') {
                Some(pos) => &buf[pos + 1..],
                None => &[][..],
            }
        } else {
            buf.as_slice()
        };
        let non_empty_lines = slice
            .split(|&b| b == b'\n')
            .filter(|line| line.iter().any(|b| !b.is_ascii_whitespace()))
            .count();
        if non_empty_lines >= max_lines || offset == 0 || window >= MAX_HUD_TAIL_BYTES {
            break String::from_utf8_lossy(slice).into_owned();
        }
        window = (window.saturating_mul(2)).min(MAX_HUD_TAIL_BYTES);
    };
    let tail: Vec<&str> = content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .rev()
        .take(max_lines)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let records: Vec<serde_json::Value> = tail
        .into_iter()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .collect();
    let latest = records.last().map(hud_latest_summary);
    HudLogData {
        exists: true,
        records,
        latest,
    }
}

fn format_hud_summary_line(latest: &serde_json::Value) -> String {
    let w = latest["width"].as_u64().unwrap_or(0);
    let h = latest["height"].as_u64().unwrap_or(0);
    let codec = latest["codec"].as_str().unwrap_or("unknown");
    let recv_fps = latest["received_fps"].as_f64().unwrap_or(0.0);
    let render_fps = latest["rendered_fps"].as_f64().unwrap_or(0.0);
    let bitrate = latest["bitrate_mbps"].as_f64().unwrap_or(0.0);
    let rtt = latest["rtt_ms"].as_u64().unwrap_or(0);
    let enc = latest["host_encode_ms"].as_f64().unwrap_or(0.0);
    let dec = latest["avg_decode_ms"].as_f64().unwrap_or(0.0);
    let q = latest["queue_render_ms"].as_f64().unwrap_or(0.0);
    format!(
        "{w}x{h} {codec} | recv={recv_fps:.1}fps render={render_fps:.1}fps | {bitrate:.2} Mbps | rtt={rtt}ms enc={enc:.2}ms dec={dec:.2}ms q={q:.2}ms"
    )
}

fn hud_log_cmd(options: &[&str], json_output: bool) -> Result<(), Error> {
    let mut lines: usize = 20;
    let mut i = 0;
    while i < options.len() {
        if options[i] == "--lines" {
            let Some(val) = options.get(i + 1) else {
                return Err(Error::Usage("Option --lines requires a positive integer.".into()));
            };
            lines = val
                .parse::<usize>()
                .ok()
                .filter(|&n| n > 0)
                .map(|n| n.min(200))
                .ok_or_else(|| Error::Usage("Option --lines requires a positive integer.".into()))?;
            i += 2;
        } else if options[i] == "--json" {
            i += 1;
        } else {
            return Err(Error::Usage(USAGE.into()));
        }
    }

    let report = hud_log_report_json(lines);
    if json_output {
        print_json(&report)
    } else if !report["exists"].as_bool().unwrap_or(false) {
        outln(format_args!(
            "No stream HUD log found ({}).",
            report["path"].as_str().unwrap_or("LOCALAPPDATA unavailable")
        ))
    } else if !report["latest"].is_null() {
        outln(format_args!(
            "Latest HUD ({} records): {}",
            report["count"].as_u64().unwrap_or(0),
            format_hud_summary_line(&report["latest"])
        ))
    } else {
        outln(format_args!("Stream HUD log exists but has no valid JSONL records."))
    }
}

pub(crate) fn hud_log_report_json(lines: usize) -> serde_json::Value {
    let clamped = lines.clamp(1, 200);
    let path = hud_log_path();
    let data = match path.as_deref() {
        Some(p) => read_hud_log_file(p, clamped),
        None => HudLogData {
            exists: false,
            records: Vec::new(),
            latest: None,
        },
    };
    let path_str = path.as_ref().map(|p| p.display().to_string());
    redact_bundle_json(json!({
        "path": path_str,
        "exists": data.exists,
        "count": data.records.len(),
        "latest": data.latest,
        "records": data.records,
    }))
}

struct TraceFilesSummary {
    latest_path: Option<PathBuf>,
    file_count: usize,
    total_bytes: u64,
    files: Vec<PathBuf>,
}

fn is_stream_trace_filename(name: &str) -> bool {
    name == "stream-trace.jsonl"
        || name == "stream-trace.jsonl.1"
        || (name.starts_with("stream-trace-")
            && (name.ends_with(".jsonl") || name.ends_with(".jsonl.1")))
}

fn collect_stream_trace_files(logs_dir: &std::path::Path) -> TraceFilesSummary {
    let Ok(entries) = std::fs::read_dir(logs_dir) else {
        return TraceFilesSummary {
            latest_path: None,
            file_count: 0,
            total_bytes: 0,
            files: Vec::new(),
        };
    };
    let mut matched: Vec<(std::time::SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name_str = name.to_str()?;
            if !is_stream_trace_filename(name_str) {
                return None;
            }
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            Some((mtime, meta.len(), entry.path()))
        })
        .collect();
    matched.sort_by(|a, b| b.0.cmp(&a.0));
    let total_bytes = matched.iter().map(|(_, len, _)| *len).sum();
    let latest_path = matched
        .iter()
        .find(|(_, _, p)| p.extension().and_then(|e| e.to_str()) == Some("jsonl"))
        .or_else(|| matched.first())
        .map(|(_, _, p)| p.clone());
    let files = matched.into_iter().map(|(_, _, p)| p).collect::<Vec<_>>();
    TraceFilesSummary {
        latest_path,
        file_count: files.len(),
        total_bytes,
        files,
    }
}

fn trace_status_json() -> serde_json::Value {
    let env_enabled = std::env::var("PIULINK_STREAM_TRACE")
        .ok()
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "on" | "ON"));
    let Some(base) = client_local_data_dir() else {
        return json!({
            "enabled": env_enabled,
            "envOverride": env_enabled,
            "flagExists": false,
            "flagPath": serde_json::Value::Null,
            "logPath": serde_json::Value::Null,
            "fileCount": 0,
            "logBytes": 0,
        });
    };
    let flag_path = base.join("debug-trace.flag");
    let logs_dir = base.join("logs");
    let scan = collect_stream_trace_files(&logs_dir);
    let display_log_path = scan
        .latest_path
        .unwrap_or_else(|| logs_dir.join("stream-trace-<pid>.jsonl"));
    let flag_exists = flag_path.exists();
    json!({
        "enabled": flag_exists || env_enabled,
        "envOverride": env_enabled,
        "flagExists": flag_exists,
        "flagPath": flag_path.display().to_string(),
        "logPath": display_log_path.display().to_string(),
        "fileCount": scan.file_count,
        "logBytes": scan.total_bytes,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DoctorFinding {
    pub code: String,
    pub severity: &'static str,
    pub summary: String,
    pub suggested_command: String,
}

fn evaluate_doctor_health(
    saved_host_count: usize,
    hud_latest: Option<&serde_json::Value>,
    error_warn_events: &[serde_json::Value],
) -> (&'static str, Vec<DoctorFinding>) {
    let mut findings = Vec::new();

    if saved_host_count == 0 {
        findings.push(DoctorFinding {
            code: "client.no_saved_hosts".into(),
            severity: "info",
            summary: "No saved Host profiles are configured on this client yet.".into(),
            suggested_command: "piulink discover --json".into(),
        });
    }

    if let Some(latest) = hud_latest.filter(|v| v.is_object()) {
        if let Some(enc) = latest.get("host_encode_ms").and_then(serde_json::Value::as_f64) {
            if enc > 16.0 {
                findings.push(DoctorFinding {
                    code: "hud.high_host_encode_latency".into(),
                    severity: "error",
                    summary: format!(
                        "Host encode latency is critically high ({enc:.1} ms > 16.0 ms)."
                    ),
                    suggested_command: "piulink-host doctor --json".into(),
                });
            } else if enc > 8.0 {
                findings.push(DoctorFinding {
                    code: "hud.elevated_host_encode_latency".into(),
                    severity: "warning",
                    summary: format!("Host encode latency is elevated ({enc:.1} ms > 8.0 ms)."),
                    suggested_command: "piulink-host stream-log --lines 30 --json".into(),
                });
            }
        }
        if let Some(dec) = latest.get("avg_decode_ms").and_then(serde_json::Value::as_f64) {
            if dec > 12.0 {
                findings.push(DoctorFinding {
                    code: "hud.high_client_decode_latency".into(),
                    severity: "error",
                    summary: format!(
                        "Client video decode latency is critically high ({dec:.1} ms > 12.0 ms)."
                    ),
                    suggested_command: "piulink prefs show --json".into(),
                });
            } else if dec > 6.0 {
                findings.push(DoctorFinding {
                    code: "hud.elevated_client_decode_latency".into(),
                    severity: "warning",
                    summary: format!(
                        "Client video decode latency is elevated ({dec:.1} ms > 6.0 ms)."
                    ),
                    suggested_command: "piulink prefs show --json".into(),
                });
            }
        }
        if let Some(q) = latest
            .get("queue_render_ms")
            .and_then(serde_json::Value::as_f64)
        {
            if q > 20.0 {
                findings.push(DoctorFinding {
                    code: "hud.high_render_queue_latency".into(),
                    severity: "error",
                    summary: format!(
                        "Client render queue latency is critically high ({q:.1} ms > 20.0 ms)."
                    ),
                    suggested_command: "piulink trace-log --lines 30 --json".into(),
                });
            } else if q > 10.0 {
                findings.push(DoctorFinding {
                    code: "hud.elevated_render_queue_latency".into(),
                    severity: "warning",
                    summary: format!(
                        "Client render queue latency is elevated ({q:.1} ms > 10.0 ms)."
                    ),
                    suggested_command: "piulink hud-log --lines 20 --json".into(),
                });
            }
        }
        if let Some(rtt) = latest.get("rtt_ms").and_then(serde_json::Value::as_f64) {
            if rtt > 80.0 {
                findings.push(DoctorFinding {
                    code: "hud.high_network_rtt".into(),
                    severity: "error",
                    summary: format!("Stream round-trip latency is high ({rtt:.0} ms > 80 ms)."),
                    suggested_command: "piulink routes --probe-all --json".into(),
                });
            } else if rtt > 35.0 {
                findings.push(DoctorFinding {
                    code: "hud.elevated_network_rtt".into(),
                    severity: "warning",
                    summary: format!(
                        "Stream round-trip latency is elevated ({rtt:.0} ms > 35 ms)."
                    ),
                    suggested_command: "piulink qos-probe --json".into(),
                });
            }
        }
    }

    let mut auth_tls_sev: Option<&'static str> = None;
    let mut connect_timeout_sev: Option<&'static str> = None;
    let mut decoder_sev: Option<&'static str> = None;
    let mut tunnel_sev: Option<&'static str> = None;
    let mut other_sev: Option<&'static str> = None;

    let bump_sev = |slot: &mut Option<&'static str>, is_err: bool| {
        let next = if is_err { "error" } else { "warning" };
        if *slot != Some("error") {
            *slot = Some(next);
        }
    };

    for ev in error_warn_events {
        let is_err = ev
            .get("level")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|l| matches!(l.to_ascii_lowercase().as_str(), "error" | "err"));
        let text = ev.to_string().to_ascii_lowercase();
        if text.contains("tls")
            || text.contains("rejected")
            || text.contains("fingerprint")
            || text.contains("cert")
            || text.contains("auth")
        {
            bump_sev(&mut auth_tls_sev, is_err);
        } else if text.contains("connect")
            || text.contains("timeout")
            || text.contains("unreachable")
            || text.contains("refused")
        {
            bump_sev(&mut connect_timeout_sev, is_err);
        } else if text.contains("decode")
            || text.contains("codec")
            || text.contains("stream")
            || text.contains("video")
        {
            bump_sev(&mut decoder_sev, is_err);
        } else if text.contains("tunnel")
            || text.contains("stun")
            || text.contains("ice")
            || text.contains("invite")
            || text.contains("rendezvous")
        {
            bump_sev(&mut tunnel_sev, is_err);
        } else {
            bump_sev(&mut other_sev, is_err);
        }
    }

    if let Some(severity) = auth_tls_sev {
        findings.push(DoctorFinding {
            code: "events.connect_auth_or_tls".into(),
            severity,
            summary: "Recent connection TLS, identity verification, or authorization failures were recorded.".into(),
            suggested_command: "piulink logs --lines 30 --json".into(),
        });
    }
    if let Some(severity) = connect_timeout_sev {
        findings.push(DoctorFinding {
            code: "events.connect_timeout_or_unreachable".into(),
            severity,
            summary: "Recent Host connection timeouts or unreachable errors were recorded.".into(),
            suggested_command: "piulink routes --probe-all --json".into(),
        });
    }
    if let Some(severity) = decoder_sev {
        findings.push(DoctorFinding {
            code: "events.stream_or_decoder".into(),
            severity,
            summary: "Recent stream pipeline or video decoder issues were recorded.".into(),
            suggested_command: "piulink stream-stats --json".into(),
        });
    }
    if let Some(severity) = tunnel_sev {
        findings.push(DoctorFinding {
            code: "events.tunnel_or_nat".into(),
            severity,
            summary: "Recent P2P tunnel, STUN, or invitation traversal issues were recorded.".into(),
            suggested_command: "piulink tunnel --json".into(),
        });
    }
    if let Some(severity) = other_sev {
        findings.push(DoctorFinding {
            code: "events.recent_errors_or_warnings".into(),
            severity,
            summary: format!(
                "{} recent client diagnostic warning/error event(s) were recorded.",
                error_warn_events.len()
            ),
            suggested_command: "piulink logs --lines 30 --json".into(),
        });
    }

    let overall_status = if findings.iter().any(|f| f.severity == "error") {
        "unhealthy"
    } else if findings.iter().any(|f| f.severity == "warning") {
        "degraded"
    } else {
        "healthy"
    };
    (overall_status, findings)
}

fn doctor_exit_code(overall_status: &str, strict_exit: bool) -> u8 {
    if !strict_exit {
        return 0;
    }
    match overall_status {
        "healthy" => 0,
        "degraded" => 4,
        "unhealthy" => 3,
        _ => 3,
    }
}

pub(crate) fn doctor_report_json() -> serde_json::Value {
    redact_bundle_json(build_doctor_json())
}

fn doctor_cmd(options: &[&str], json_output: bool) -> Result<u8, Error> {
    let mut strict_exit = false;
    for &opt in options {
        if opt == "--strict-exit" {
            strict_exit = true;
        } else {
            return Err(Error::Usage(
                "Usage: piulink doctor [--strict-exit] [--json]".into(),
            ));
        }
    }

    let report = build_doctor_json();
    let overall_status = report["overallStatus"].as_str().unwrap_or("healthy");
    if json_output {
        print_json(&report)?;
    } else {
        outln(format_args!(
            "=== PiuLink Client Doctor [{}] ===",
            overall_status.to_ascii_uppercase()
        ))?;
        outln(format_args!(
            "Version: {} ({}/{}) | Saved hosts: {} | Custom port: {} | Trace: {}",
            report["version"].as_str().unwrap_or(""),
            report["platform"].as_str().unwrap_or(""),
            report["arch"].as_str().unwrap_or(""),
            report["savedHostCount"].as_u64().unwrap_or(0),
            report["customPort"]
                .as_u64()
                .map_or_else(|| "default (48989)".to_string(), |p| p.to_string()),
            if report["trace"]["enabled"].as_bool().unwrap_or(false) {
                "ON"
            } else {
                "OFF"
            }
        ))?;
        if !report["hud"]["latest"].is_null() {
            outln(format_args!(
                "Latest HUD: {}",
                format_hud_summary_line(&report["hud"]["latest"])
            ))?;
        } else {
            outln(format_args!(
                "Latest HUD: none (exists={})",
                report["hud"]["exists"].as_bool().unwrap_or(false)
            ))?;
        }
        outln(format_args!(
            "Recent stream events: {} | ERROR/WARN events: {}",
            report["streamStats"]["count"].as_u64().unwrap_or(0),
            report["errorWarnEvents"]["count"].as_u64().unwrap_or(0)
        ))?;
        if let Some(findings) = report["findings"].as_array() {
            for f in findings {
                outln(format_args!(
                    "  [{}] {}: {} (try: {})",
                    f["severity"].as_str().unwrap_or("info"),
                    f["code"].as_str().unwrap_or(""),
                    f["summary"].as_str().unwrap_or(""),
                    f["suggestedCommand"].as_str().unwrap_or("")
                ))?;
            }
        }
    }
    Ok(doctor_exit_code(overall_status, strict_exit))
}

fn logs_cmd(options: &[&str], json_output: bool) -> Result<(), Error> {
    let mut lines: usize = 30;
    let mut i = 0;
    while i < options.len() {
        if options[i] == "--lines" {
            let Some(val) = options.get(i + 1) else {
                return Err(Error::Usage("Option --lines requires a positive integer.".into()));
            };
            lines = val
                .parse::<usize>()
                .ok()
                .filter(|&n| n > 0)
                .map(|n| n.min(200))
                .ok_or_else(|| Error::Usage("Option --lines requires a positive integer.".into()))?;
            i += 2;
        } else if options[i] == "--json" {
            i += 1;
        } else {
            return Err(Error::Usage(USAGE.into()));
        }
    }
    let all = settings::diagnostic_events_json();
    let start = all.len().saturating_sub(lines);
    let recent = &all[start..];
    if json_output {
        print_json(&json!({
            "platform": "windows-client",
            "count": recent.len(),
            "events": recent,
        }))
    } else if recent.is_empty() {
        outln(format_args!("No recent anonymized client diagnostic events."))
    } else {
        for ev in recent {
            outln(format_args!("{ev}"))?;
        }
        Ok(())
    }
}

fn skill_cmd(options: &[&str], json_output: bool) -> Result<u8, Error> {
    let sub = options.iter().copied().find(|a| !a.starts_with('-')).unwrap_or("show");
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    let targets = [
        ("agents", [".agents", "skills"]),
        ("claude", [".claude", "skills"]),
        ("codex", [".codex", "skills"]),
        ("cursor", [".cursor", "skills"]),
        ("gemini", [".gemini", "skills"]),
    ];

    match sub {
        "show" => {
            io::stdout()
                .write_all(EMBEDDED_DIAGNOSE_SKILL.as_bytes())
                .map_err(|e| Error::Operation(e.to_string()))?;
            Ok(0)
        }
        "status" => {
            let Some(home) = home else {
                return Err(Error::Operation("Unable to determine user home directory.".into()));
            };
            let items: Vec<_> = targets
                .iter()
                .map(|(name, rel)| {
                    let root = home.join(rel[0]).join(rel[1]).join("piulink-diagnose");
                    let path = root.join("SKILL.md");
                    let installed = path.exists();
                    let up_to_date = installed
                        && EMBEDDED_DIAGNOSE_SKILL_FILES.iter().all(|(rel_file, expected)| {
                            std::fs::read_to_string(root.join(rel_file))
                                .is_ok_and(|c| c == *expected)
                        });
                    json!({
                        "agent": name,
                        "path": path.display().to_string(),
                        "installed": installed,
                        "upToDate": up_to_date,
                    })
                })
                .collect();
            if json_output {
                print_json(&json!({ "skill": "piulink-diagnose", "targets": items }))?;
            } else {
                for item in &items {
                    let state = if !item["installed"].as_bool().unwrap_or(false) {
                        "not-installed"
                    } else if item["upToDate"].as_bool().unwrap_or(false) {
                        "up-to-date"
                    } else {
                        "outdated"
                    };
                    outln(format_args!(
                        "{}\t{}\t{}",
                        item["agent"].as_str().unwrap_or(""),
                        state,
                        item["path"].as_str().unwrap_or("")
                    ))?;
                }
            }
            Ok(0)
        }
        "install" => {
            let mut agent_filter: Option<String> = None;
            let mut custom_path: Option<PathBuf> = None;
            let mut i = 0;
            while i < options.len() {
                match options[i] {
                    "--agent" => {
                        let Some(val) = options.get(i + 1) else {
                            return Err(Error::Usage("Option --agent requires a value.".into()));
                        };
                        agent_filter = Some(val.to_ascii_lowercase());
                        i += 2;
                    }
                    "--path" => {
                        let Some(val) = options.get(i + 1) else {
                            return Err(Error::Usage("Option --path requires a value.".into()));
                        };
                        custom_path = Some(PathBuf::from(val));
                        i += 2;
                    }
                    _ => i += 1,
                }
            }

            let mut dests: Vec<(String, PathBuf)> = Vec::new();
            if let Some(dir) = custom_path {
                dests.push((
                    "custom".to_string(),
                    dir.join("piulink-diagnose").join("SKILL.md"),
                ));
            } else {
                let Some(home) = home else {
                    return Err(Error::Operation("Unable to determine user home directory.".into()));
                };
                let filter = agent_filter.as_deref().unwrap_or("all");
                for (name, rel) in &targets {
                    if filter == "all" || filter == *name {
                        dests.push((
                            (*name).to_string(),
                            home.join(rel[0]).join(rel[1]).join("piulink-diagnose").join("SKILL.md"),
                        ));
                    }
                }
                if dests.is_empty() {
                    return Err(Error::Usage(
                        "Invalid --agent. Use claude, codex, cursor, gemini, agents, or all.".into(),
                    ));
                }
            }

            let mut installed = Vec::with_capacity(dests.len());
            for (agent, path) in &dests {
                let root = path
                    .parent()
                    .ok_or_else(|| Error::Operation("Invalid skill destination path.".into()))?;
                for (rel_file, content) in EMBEDDED_DIAGNOSE_SKILL_FILES {
                    let target_file = root.join(rel_file);
                    if let Some(parent) = target_file.parent() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| Error::Operation(e.to_string()))?;
                    }
                    std::fs::write(&target_file, content.as_bytes())
                        .map_err(|e| Error::Operation(e.to_string()))?;
                }
                installed.push(json!({
                    "agent": agent,
                    "path": path.display().to_string(),
                    "fileCount": EMBEDDED_DIAGNOSE_SKILL_FILES.len(),
                }));
            }
            if json_output {
                print_json(&json!({ "skill": "piulink-diagnose", "installed": installed }))?;
            } else {
                for (agent, path) in &dests {
                    outln(format_args!(
                        "Installed piulink-diagnose ({agent}) -> {}",
                        path.display()
                    ))?;
                }
            }
            Ok(0)
        }
        _ => Err(Error::Usage(
            "Usage: piulink skill <show|status|install> [--agent claude|codex|cursor|gemini|agents|all] [--path DIR] [--json]".into(),
        )),
    }
}

fn handle_trace_command(mode: &str, json_output: bool) -> Result<(), Error> {
    let base = client_local_data_dir()
        .ok_or_else(|| Error::Operation("无法定位 LOCALAPPDATA 目录。".into()))?;
    let flag_path = base.join("debug-trace.flag");
    let logs_dir = base.join("logs");
    match mode {
        "on" | "enable" | "1" => {
            std::fs::create_dir_all(&base)
                .map_err(|e| Error::Operation(format!("无法创建配置目录：{e}")))?;
            std::fs::write(&flag_path, "1\n")
                .map_err(|e| Error::Operation(format!("无法开启详细串流日志：{e}")))?;
        }
        "off" | "disable" | "0" => {
            let _ = std::fs::remove_file(&flag_path);
        }
        "clear" => {
            for file in collect_stream_trace_files(&logs_dir).files {
                let _ = std::fs::remove_file(file);
            }
        }
        "status" => {}
        _ => {
            return Err(Error::Usage(
                "Usage: piulink trace <on|off|status|clear> [--json]".into(),
            ));
        }
    }
    let status = trace_status_json();
    if json_output {
        print_json(&status)?;
    } else {
        outln(format_args!(
            "stream-trace: {}\nlog: {} ({} files, {} bytes)",
            if status["enabled"].as_bool().unwrap_or(false) { "ON" } else { "OFF" },
            status["logPath"].as_str().unwrap_or(""),
            status["fileCount"].as_u64().unwrap_or(0),
            status["logBytes"].as_u64().unwrap_or(0),
        ))?;
    }
    Ok(())
}

fn trace_log_cmd(options: &[&str], json_output: bool) -> Result<(), Error> {
    let mut lines: usize = 30;
    let mut i = 0;
    while i < options.len() {
        if options[i] == "--lines" {
            let Some(val) = options.get(i + 1) else {
                return Err(Error::Usage("Option --lines requires a positive integer.".into()));
            };
            lines = val
                .parse::<usize>()
                .ok()
                .filter(|&n| n > 0)
                .map(|n| n.min(200))
                .ok_or_else(|| Error::Usage("Option --lines requires a positive integer.".into()))?;
            i += 2;
        } else {
            return Err(Error::Usage(USAGE.into()));
        }
    }
    let report = trace_log_report_json(lines);
    if json_output {
        print_json(&report)
    } else if report["count"].as_u64().unwrap_or(0) == 0 {
        outln(format_args!("No stream trace records found."))
    } else {
        if let Some(records) = report["records"].as_array() {
            for rec in records {
                outln(format_args!("{rec}"))?;
            }
        }
        Ok(())
    }
}

pub(crate) fn trace_log_report_json(lines: usize) -> serde_json::Value {
    let clamped = lines.clamp(1, 200);
    let scan = client_local_data_dir()
        .map(|b| collect_stream_trace_files(&b.join("logs")))
        .unwrap_or(TraceFilesSummary {
            latest_path: None,
            file_count: 0,
            total_bytes: 0,
            files: Vec::new(),
        });
    let records = scan
        .latest_path
        .as_deref()
        .map(|p| read_hud_log_file(p, clamped).records)
        .unwrap_or_default();
    let latest_str = scan.latest_path.as_ref().map(|p| p.display().to_string());
    redact_bundle_json(json!({
        "latestPath": latest_str,
        "fileCount": scan.file_count,
        "totalBytes": scan.total_bytes,
        "count": records.len(),
        "records": records,
    }))
}

fn build_doctor_json() -> serde_json::Value {
    let exe = exe_path();
    let version = settings::installed_version_label(&exe);
    let env = settings::diagnostic_env_summary();
    let saved_count = profiles::hosts().map(|list| list.len()).unwrap_or(0);
    let custom_port = crate::devices::custom_port();
    let all_events = settings::diagnostic_events_json();
    let stream_events = filter_stream_events(&all_events, 10);
    let error_warn_events = filter_error_warn_events(&all_events, 20);
    let hud_path = hud_log_path();
    let hud_data = match hud_path.as_deref() {
        Some(p) => read_hud_log_file(p, 20),
        None => HudLogData {
            exists: false,
            records: Vec::new(),
            latest: None,
        },
    };
    let trace = trace_status_json();
    let (overall_status, findings) =
        evaluate_doctor_health(saved_count, hud_data.latest.as_ref(), &error_warn_events);
    json!({
        "overallStatus": overall_status,
        "findings": findings,
        "version": version,
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "env": env,
        "savedHostCount": saved_count,
        "customPort": custom_port,
        "hud": {
            "exists": hud_data.exists,
            "path": hud_path.as_ref().map(|p| p.display().to_string()),
            "latest": hud_data.latest,
        },
        "streamStats": {
            "count": stream_events.len(),
            "events": stream_events,
        },
        "errorWarnEvents": {
            "count": error_warn_events.len(),
            "events": error_warn_events,
        },
        "trace": trace,
    })
}

fn redact_bundle_json(val: serde_json::Value) -> serde_json::Value {
    match val {
        serde_json::Value::String(s) => {
            serde_json::Value::String(crate::ai_assist::sanitize_and_truncate_output(&s, 2048))
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(redact_bundle_json).collect())
        }
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.into_iter()
                .map(|(k, v)| (k, redact_bundle_json(v)))
                .collect(),
        ),
        other => other,
    }
}

fn locate_local_host_cli(client_exe: &std::path::Path) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = client_exe.parent() {
        candidates.push(dir.join("piulink-host.exe"));
        if let Some(parent) = dir.parent() {
            candidates.push(parent.join("PiuLink Host").join("piulink-host.exe"));
        }
    }
    candidates.push(PathBuf::from(
        r"C:\Program Files\ATIPiu Labs\PiuLink Host\piulink-host.exe",
    ));
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        candidates.push(
            local
                .join("ATIPiu Labs")
                .join("PiuLink Host")
                .join("piulink-host.exe"),
        );
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn capture_local_host_summary_json(host_cli: &std::path::Path) -> serde_json::Value {
    use std::io::Read as _;
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = match Command::new(host_cli)
        .args(["summary", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(c) => c,
        Err(err) => {
            return json!({
                "collected": false,
                "error": crate::ai_assist::sanitize_and_truncate_output(&err.to_string(), 256),
            });
        }
    };

    let mut stdout_pipe = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut out) = stdout_pipe {
            let _ = out.take(512 * 1024).read_to_end(&mut buf);
        }
        buf
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(6);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return json!({
                    "collected": false,
                    "error": "piulink-host summary --json timed out after 6s",
                });
            }
        }
    }
    let out_bytes = reader.join().unwrap_or_default();
    match serde_json::from_slice::<serde_json::Value>(&out_bytes) {
        Ok(parsed) => json!({
            "collected": true,
            "summary": redact_bundle_json(parsed),
        }),
        Err(err) => json!({
            "collected": false,
            "error": format!("Failed to parse piulink-host summary JSON: {err}"),
        }),
    }
}

pub(crate) fn build_bundle_json(with_host_override: Option<bool>) -> serde_json::Value {
    let exe = exe_path();
    let client_doctor = redact_bundle_json(build_doctor_json());
    let hud_records = hud_log_path()
        .as_deref()
        .map(|p| read_hud_log_file(p, 10).records)
        .unwrap_or_default();
    let trace_scan = client_local_data_dir()
        .map(|b| collect_stream_trace_files(&b.join("logs")))
        .unwrap_or(TraceFilesSummary {
            latest_path: None,
            file_count: 0,
            total_bytes: 0,
            files: Vec::new(),
        });
    let trace_records = trace_scan
        .latest_path
        .as_deref()
        .map(|p| read_hud_log_file(p, 15).records)
        .unwrap_or_default();

    let host_cli = locate_local_host_cli(&exe);
    let include_host = with_host_override.unwrap_or_else(|| host_cli.is_some());
    let local_host = if !include_host {
        json!({ "included": false, "reason": "skipped" })
    } else if let Some(ref cli_path) = host_cli {
        let mut captured = capture_local_host_summary_json(cli_path);
        captured["included"] = json!(true);
        captured
    } else {
        json!({ "included": false, "reason": "piulink-host.exe not installed on this machine" })
    };

    let generated_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    json!({
        "schema": 1,
        "kind": "piulink-offline-diagnostic-bundle",
        "generatedAtUnix": generated_unix,
        "privacyNote": "User paths, tokens/secrets, and public IPv4 addresses are automatically redacted. Review before sharing externally.",
        "client": {
            "doctor": client_doctor,
            "recentHudRecords": redact_bundle_json(json!(hud_records)),
            "recentTraceRecords": redact_bundle_json(json!(trace_records)),
        },
        "localHost": local_host,
    })
}

fn bundle_cmd(options: &[&str], json_output: bool) -> Result<(), Error> {
    let mut with_host_override: Option<bool> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut i = 0;
    while i < options.len() {
        match options[i] {
            "--with-local-host" => {
                with_host_override = Some(true);
                i += 1;
            }
            "--no-local-host" => {
                with_host_override = Some(false);
                i += 1;
            }
            "--out" => {
                let Some(val) = options.get(i + 1) else {
                    return Err(Error::Usage("Option --out requires a file path.".into()));
                };
                if val.trim().is_empty() || val.starts_with('-') {
                    return Err(Error::Usage("Option --out requires a valid file path.".into()));
                }
                out_path = Some(PathBuf::from(val));
                i += 2;
            }
            _ => {
                return Err(Error::Usage(
                    "Usage: piulink bundle [--with-local-host|--no-local-host] [--out FILE] [--json]"
                        .into(),
                ));
            }
        }
    }

    let bundle = build_bundle_json(with_host_override);

    if let Some(dest) = out_path {
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| Error::Operation(format!("Could not create output directory: {e}")))?;
        }
        let serialized = serde_json::to_vec_pretty(&bundle)
            .map_err(|e| Error::Operation(format!("Could not serialize bundle: {e}")))?;
        std::fs::write(&dest, &serialized)
            .map_err(|e| Error::Operation(format!("Could not write bundle file: {e}")))?;
        if json_output {
            print_json(&json!({
                "written": dest.display().to_string(),
                "bytes": serialized.len(),
                "localHostIncluded": bundle["localHost"]["included"],
            }))?;
        } else {
            outln(format_args!(
                "Wrote sanitized offline diagnostic bundle ({} bytes) -> {}",
                serialized.len(),
                dest.display()
            ))?;
        }
        Ok(())
    } else {
        let _ = json_output;
        print_json(&bundle)
    }
}

fn parse_invite_sanitized(raw: &str) -> Result<serde_json::Value, String> {
    let inv = Invite::parse(raw)?;
    Ok(json!({
        "valid": true,
        "serviceBase": inv.service_base(),
        "hostId": inv.host_id.to_string(),
        "roomIdPrefix": inv.room_prefix(),
        "hasHostKey": inv.has_host_key(),
        "hasSecret": inv.has_secret(),
        "portHint": inv.port_hint(),
        "hintCount": inv.hint_count(),
        "hintTypes": inv.hint_kinds(),
    }))
}

fn parse_invite_cmd(options: &[&str], json_output: bool) -> Result<u8, Error> {
    if options.len() != 1 || options[0].trim().is_empty() || options[0].starts_with('-') {
        return Err(Error::Usage(
            "Usage: piulink parse-invite <url> [--json]".into(),
        ));
    }
    match parse_invite_sanitized(options[0]) {
        Ok(val) => {
            if json_output {
                print_json(&val)?;
            } else {
                outln(format_args!("Valid PiuLink invitation:"))?;
                outln(format_args!(
                    "  Service base: {}",
                    val["serviceBase"].as_str().unwrap_or("")
                ))?;
                outln(format_args!(
                    "  Host ID:      {}",
                    val["hostId"].as_str().unwrap_or("")
                ))?;
                outln(format_args!(
                    "  Room prefix:  {}...",
                    val["roomIdPrefix"].as_str().unwrap_or("")
                ))?;
                outln(format_args!(
                    "  Credentials:  hasHostKey={} hasSecret={} | portHint={} | hints={}",
                    val["hasHostKey"].as_bool().unwrap_or(false),
                    val["hasSecret"].as_bool().unwrap_or(false),
                    val["portHint"]
                        .as_u64()
                        .map_or_else(|| "default".to_string(), |p| p.to_string()),
                    val["hintCount"].as_u64().unwrap_or(0),
                ))?;
            }
            Ok(0)
        }
        Err(err_msg) => {
            if json_output {
                print_json(&json!({
                    "valid": false,
                    "error": err_msg,
                }))?;
                Ok(64)
            } else {
                Err(Error::Usage(err_msg))
            }
        }
    }
}

const ROUTE_PROBE_TIMEOUT: Duration = Duration::from_millis(1200);

fn route_network_priority(network_type: &str) -> u8 {
    match network_type {
        "lan_ipv4" => 0,
        "ipv6" => 1,
        "tailscale" => 2,
        "hostname" => 3,
        "wan_ipv4" => 4,
        "invite" => 5,
        _ => 6,
    }
}

#[derive(Clone, Debug)]
struct EvaluatedCandidate {
    snapshot: devices::routes::RouteCandidateSnapshot,
    probed: bool,
    reachable: Option<bool>,
    latency_ms: Option<u64>,
    detail: Option<String>,
}

fn select_recommended_route_index(
    candidates: &[EvaluatedCandidate],
    probe_all: bool,
) -> Option<(usize, &'static str)> {
    if candidates.is_empty() {
        return None;
    }
    if probe_all {
        let best_direct = candidates
            .iter()
            .enumerate()
            .filter_map(|(idx, c)| {
                if c.reachable == Some(true) {
                    let ms = c.latency_ms.unwrap_or(u64::MAX);
                    let net_rank = route_network_priority(c.snapshot.network_type);
                    let active_rank = if c.snapshot.active { 0u8 } else { 1u8 };
                    Some((ms, net_rank, active_rank, idx))
                } else {
                    None
                }
            })
            .min_by_key(|&(ms, net_rank, active_rank, idx)| (ms, net_rank, active_rank, idx));
        if let Some((_, _, _, best_idx)) = best_direct {
            return Some((best_idx, "lowest_latency_reachable_direct"));
        }
        if let Some((inv_idx, _)) = candidates
            .iter()
            .enumerate()
            .find(|(_, c)| c.snapshot.kind == "invite")
        {
            return Some((inv_idx, "direct_unreachable_fallback_to_invite"));
        }
        return None;
    }
    let idx = candidates
        .iter()
        .position(|c| c.snapshot.active)
        .unwrap_or(0);
    Some((idx, "active_saved_route"))
}

pub(crate) fn routes_report_json(
    host: Option<&str>,
    probe_all: bool,
    cancel: &AtomicBool,
) -> Result<serde_json::Value, String> {
    if let Some(h) = host {
        if h.contains("://") {
            return Err(
                "Invitation URLs cannot be passed to routes; supply a saved Host name/ID or use parse-invite."
                    .into(),
            );
        }
    }
    let snapshots = devices::routes::inspect_host_routes(host)?;
    let mut hosts_out = Vec::with_capacity(snapshots.len());

    for host_snap in snapshots {
        if cancel.load(Ordering::Acquire) {
            return Err("Operation cancelled.".into());
        }
        let probe_outcomes: Vec<Option<Result<Duration, String>>> = if probe_all {
            thread::scope(|scope| {
                let handles: Vec<_> = host_snap
                    .candidates
                    .iter()
                    .map(|cand| {
                        let addr = cand
                            .address
                            .as_deref()
                            .filter(|a| !a.is_empty() && !a.contains("://"));
                        scope.spawn(move || {
                            if cancel.load(Ordering::Acquire) {
                                return None;
                            }
                            addr.map(|target| native_session::probe_port(target, ROUTE_PROBE_TIMEOUT))
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap_or(None))
                    .collect()
            })
        } else {
            vec![None; host_snap.candidates.len()]
        };

        let evaluated: Vec<EvaluatedCandidate> = host_snap
            .candidates
            .into_iter()
            .zip(probe_outcomes)
            .map(|(snapshot, outcome)| match outcome {
                Some(Ok(elapsed)) => {
                    let ms = (elapsed.as_secs_f64() * 1000.0).round().max(1.0) as u64;
                    EvaluatedCandidate {
                        snapshot,
                        probed: true,
                        reachable: Some(true),
                        latency_ms: Some(ms),
                        detail: Some(format!("responded in {ms} ms")),
                    }
                }
                Some(Err(err)) => EvaluatedCandidate {
                    snapshot,
                    probed: true,
                    reachable: Some(false),
                    latency_ms: None,
                    detail: Some(crate::ai_assist::sanitize_and_truncate_output(&err, 200)),
                },
                None => EvaluatedCandidate {
                    snapshot,
                    probed: false,
                    reachable: None,
                    latency_ms: None,
                    detail: None,
                },
            })
            .collect();

        let recommended = select_recommended_route_index(&evaluated, probe_all);
        let recommended_summary = recommended.map(|(idx, reason)| {
            let c = &evaluated[idx];
            json!({
                "index": idx,
                "id": c.snapshot.id,
                "label": c.snapshot.label,
                "kind": c.snapshot.kind,
                "networkType": c.snapshot.network_type,
                "address": c.snapshot.address,
                "latencyMs": c.latency_ms,
                "reason": reason,
            })
        });

        let candidates_json: Vec<serde_json::Value> = evaluated
            .iter()
            .enumerate()
            .map(|(idx, c)| {
                let is_rec = recommended.is_some_and(|(rec_idx, _)| rec_idx == idx);
                json!({
                    "id": c.snapshot.id,
                    "label": c.snapshot.label,
                    "kind": c.snapshot.kind,
                    "networkType": c.snapshot.network_type,
                    "address": c.snapshot.address,
                    "active": c.snapshot.active,
                    "lastUsed": c.snapshot.last_used,
                    "probed": c.probed,
                    "reachable": c.reachable,
                    "latencyMs": c.latency_ms,
                    "detail": c.detail,
                    "recommended": is_rec,
                })
            })
            .collect();

        hosts_out.push(json!({
            "id": host_snap.profile_id,
            "name": host_snap.name,
            "primaryAddress": host_snap.primary_address,
            "fixedRoute": host_snap.fixed,
            "recommendedRoute": recommended_summary,
            "candidates": candidates_json,
        }));
    }

    Ok(json!({
        "probeAll": probe_all,
        "count": hosts_out.len(),
        "hosts": hosts_out,
    }))
}

fn routes_cmd(options: &[&str], json_output: bool, cancel: &AtomicBool) -> Result<(), Error> {
    let mut probe_all = false;
    let mut host_filter: Option<&str> = None;
    for &opt in options {
        if opt == "--probe-all" {
            probe_all = true;
        } else if !opt.starts_with('-') && host_filter.is_none() {
            host_filter = Some(opt);
        } else {
            return Err(Error::Usage(
                "Usage: piulink routes [<host>] [--probe-all] [--json]".into(),
            ));
        }
    }

    let report = routes_report_json(host_filter, probe_all, cancel).map_err(|msg| {
        if msg.contains("Invitation URLs") || msg.contains("请选择") || msg.contains("找不到") {
            Error::Usage(msg)
        } else {
            Error::Operation(msg)
        }
    })?;
    if cancel.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }

    if json_output {
        print_json(&report)
    } else {
        let Some(hosts) = report["hosts"].as_array() else {
            return Ok(());
        };
        if hosts.is_empty() {
            return outln(format_args!("No saved Hosts."));
        }
        for h in hosts {
            outln(format_args!(
                "Host: {} ({}) [id={}]",
                h["name"].as_str().unwrap_or(""),
                h["primaryAddress"].as_str().unwrap_or(""),
                h["id"].as_str().unwrap_or("")
            ))?;
            if let Some(cands) = h["candidates"].as_array() {
                for c in cands {
                    let addr = c["address"].as_str().unwrap_or("<p2p-invite>");
                    let active_tag = if c["active"].as_bool().unwrap_or(false) {
                        " [active]"
                    } else {
                        ""
                    };
                    let rec_tag = if c["recommended"].as_bool().unwrap_or(false) {
                        " [RECOMMENDED]"
                    } else {
                        ""
                    };
                    let probe_str = if c["probed"].as_bool().unwrap_or(false) {
                        if c["reachable"].as_bool().unwrap_or(false) {
                            format!(" -> REACHABLE ({} ms)", c["latencyMs"].as_u64().unwrap_or(0))
                        } else {
                            " -> UNREACHABLE".to_string()
                        }
                    } else {
                        String::new()
                    };
                    outln(format_args!(
                        "  - [{} / {}] {}{}{}{}",
                        c["kind"].as_str().unwrap_or(""),
                        c["networkType"].as_str().unwrap_or(""),
                        addr,
                        active_tag,
                        probe_str,
                        rec_tag
                    ))?;
                }
            }
        }
        Ok(())
    }
}

fn validate_persisted_prefs_options(
    base: StreamSettings,
    display: Option<String>,
    options: &[&str],
) -> Result<(StreamSettings, Option<String>), String> {
    if options.is_empty() {
        return Err(
            "Supply at least one stream preference option (e.g. --codec hevc --fps 60).".into(),
        );
    }
    let (settings, next_display, privacy, pwd, pwd_stdin) = stream_options(base, display, options)?;
    if privacy || pwd.is_some() || pwd_stdin {
        return Err(
            "--password, --password-stdin, and --privacy are per-session stream options and cannot be persisted in prefs."
                .into(),
        );
    }
    Ok((settings, next_display))
}

fn format_stream_settings_summary(s: &StreamSettings, display_id: Option<&str>) -> String {
    let bitrate_label = if s.auto_bitrate {
        format!("auto ({}, cap {} kbps)", s.auto_bitrate_preference, s.bitrate_kbps)
    } else {
        format!("{} kbps (manual)", s.bitrate_kbps)
    };
    format!(
        "{} @ {}fps | codec={} | bitrate={} | mode={} | hdr={} | audio={} | displayId={}",
        s.resolution,
        s.frames_per_second,
        s.video_codec,
        bitrate_label,
        s.display_mode,
        if s.enable_hdr { "on" } else { "off" },
        s.audio_configuration,
        display_id.unwrap_or("auto")
    )
}

fn prefs_cmd(options: &[&str], json_output: bool, cancel: &AtomicBool) -> Result<(), Error> {
    let usage = || {
        Error::Usage(
            "Usage: piulink prefs <show|set|reset> [<host>] [options] [--json]".into(),
        )
    };
    let (action, rest) = match options.split_first() {
        None => ("show", &[][..]),
        Some((&act, tail)) => (act, tail),
    };
    match action {
        "show" => {
            if rest.len() > 1 {
                return Err(usage());
            }
            if let Some(&host_arg) = rest.first() {
                let saved = profiles::find_saved(host_arg)?;
                let has_custom = saved.stream_settings.is_some();
                let effective = saved
                    .stream_settings
                    .unwrap_or_else(devices::load_default_stream_settings);
                if json_output {
                    print_json(&json!({
                        "scope": "host",
                        "id": saved.id,
                        "name": saved.name,
                        "address": saved.address,
                        "displayId": saved.display_id,
                        "hasCustomStreamSettings": has_custom,
                        "streamSettings": effective,
                    }))?;
                } else {
                    outln(format_args!(
                        "Host prefs for {} ({}) [custom={}]:\n  {}",
                        saved.name,
                        saved.id,
                        has_custom,
                        format_stream_settings_summary(&effective, saved.display_id.as_deref())
                    ))?;
                }
            } else {
                let defaults = devices::load_default_stream_settings();
                if json_output {
                    print_json(&json!({
                        "scope": "default",
                        "id": serde_json::Value::Null,
                        "name": serde_json::Value::Null,
                        "displayId": serde_json::Value::Null,
                        "streamSettings": defaults,
                    }))?;
                } else {
                    outln(format_args!(
                        "Default stream prefs:\n  {}",
                        format_stream_settings_summary(&defaults, None)
                    ))?;
                }
            }
            Ok(())
        }
        "set" => {
            let Some((&host_arg, opt_args)) = rest.split_first() else {
                return Err(usage());
            };
            if opt_args.is_empty() {
                return Err(Error::Usage(
                    "Supply at least one stream option for `piulink prefs set <host> ...`.".into(),
                ));
            }
            let saved = profiles::find_saved(host_arg)?;
            let id: Uuid = saved
                .id
                .parse()
                .map_err(|_| Error::Operation("Invalid saved Host UUID.".into()))?;
            let updated = profiles::configure(id, cancel, |current| {
                let base = current
                    .stream_settings
                    .clone()
                    .unwrap_or_else(devices::load_default_stream_settings);
                let display = current.display_id.clone();
                validate_persisted_prefs_options(base, display, opt_args)
            })?;
            let effective = updated
                .stream_settings
                .unwrap_or_else(devices::load_default_stream_settings);
            if json_output {
                print_json(&json!({
                    "scope": "host",
                    "id": id.to_string(),
                    "name": updated.name,
                    "address": updated.address,
                    "displayId": updated.display_id,
                    "streamSettings": effective,
                }))?;
            } else {
                outln(format_args!(
                    "Updated stream prefs for {} ({id}):\n  {}",
                    updated.name,
                    format_stream_settings_summary(&effective, updated.display_id.as_deref())
                ))?;
            }
            Ok(())
        }
        "reset" => {
            if rest.len() != 1 {
                return Err(usage());
            }
            let saved = profiles::find_saved(rest[0])?;
            let id: Uuid = saved
                .id
                .parse()
                .map_err(|_| Error::Operation("Invalid saved Host UUID.".into()))?;
            let updated = profiles::reset_stream_settings(id, cancel)?;
            let effective = updated
                .stream_settings
                .unwrap_or_else(devices::load_default_stream_settings);
            if json_output {
                print_json(&json!({
                    "scope": "host",
                    "reset": true,
                    "id": id.to_string(),
                    "name": updated.name,
                    "address": updated.address,
                    "displayId": updated.display_id,
                    "streamSettings": effective,
                }))?;
            } else {
                outln(format_args!(
                    "Reset stream prefs for {} ({id}) to defaults:\n  {}",
                    updated.name,
                    format_stream_settings_summary(&effective, updated.display_id.as_deref())
                ))?;
            }
            Ok(())
        }
        _ => Err(usage()),
    }
}

pub(crate) fn probe_report_json(
    host: &str,
    cancel: &AtomicBool,
) -> Result<serde_json::Value, String> {
    let trimmed = host.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.contains("://") {
        return Err(
            "Supply a saved Host name/UUID or direct host[:port] (do not pass raw invite URLs)."
                .into(),
        );
    }
    let target = profiles::target(trimmed).map_err(|e| match e {
        profiles::Error::Usage(m) | profiles::Error::Operation(m) => m,
    })?;
    let (address, _route) = resolve(target, cancel).map_err(|e| match e {
        Error::Usage(m) | Error::Operation(m) => m,
        Error::Cancelled => "Operation cancelled.".into(),
    })?;
    let endpoint = Endpoint::parse(&address)?;
    let (reachable, latency, latency_ms, detail) =
        match native_session::probe_port(&address, PROBE_TIMEOUT) {
            Ok(elapsed) => {
                let millis = (elapsed.as_secs_f64() * 1000.0).round().max(1.0);
                (
                    true,
                    Some(timespan(elapsed)),
                    Some(millis as u64),
                    format!("Sunshine control port responded in {millis:.0} ms."),
                )
            }
            Err(error) => (
                false,
                None,
                None,
                format!(
                    "Could not reach {}:{}: {error}",
                    endpoint.host, endpoint.port
                ),
            ),
        };
    Ok(redact_bundle_json(json!({
        "isReachable": reachable,
        "latency": latency,
        "latencyMs": latency_ms,
        "detail": detail,
        "error": serde_json::Value::Null,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_preserve_profile_and_apply_ordered_overrides() {
        let mut saved = StreamSettings::default();
        saved.extras.gather_windows = true;
        let (settings, display, privacy, password, password_stdin) = stream_options(
            saved,
            Some("physical".into()),
            &[
                "--bitrate",
                "15000",
                "--auto-bitrate",
                "stable",
                "--privacy",
                "on",
                "--password-stdin",
            ],
        )
        .unwrap();
        assert_eq!(settings.bitrate_kbps, 15000);
        assert!(settings.auto_bitrate && settings.extras.gather_windows && privacy);
        assert_eq!(settings.auto_bitrate_preference, "stable");
        assert_eq!(display.as_deref(), Some("physical"));
        assert!(password.is_none());
        assert!(password_stdin);
        let (_, _, _, pwd, _) =
            stream_options(StreamSettings::default(), None, &["--password", "12345678"]).unwrap();
        assert_eq!(pwd.as_deref().map(String::as_str), Some("12345678"));
        assert!(stream_options(StreamSettings::default(), None, &["--password", ""]).is_err());
        assert!(stream_options(StreamSettings::default(), None, &["--fps", "+30"]).is_err());
    }

    #[test]
    fn protected_input_reads_one_bounded_utf8_line() {
        let pin = read_protected_line(&b"0024\r\ncancel\n"[..], 4)
            .unwrap()
            .unwrap();
        assert_eq!(pin.as_str(), "0024");
        assert!(read_protected_line(&b"00000\n"[..], 4).is_err());
        assert!(read_protected_line(&b""[..], 4).unwrap().is_none());
    }

    #[test]
    fn probe_latency_uses_the_windows_cli_timespan_format() {
        assert_eq!(timespan(Duration::from_micros(35_921)), "00:00:00.0359210");
        assert_eq!(timespan(Duration::from_secs(2)), "00:00:02");
    }

    #[test]
    fn trust_fingerprint_requires_exact_full_sha256() {
        let full = "0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF";
        let full_lower_colon = full
            .to_ascii_lowercase()
            .as_bytes()
            .chunks(2)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect::<Vec<_>>()
            .join(":");
        let mut wrong = full.to_owned();
        wrong.replace_range(63..64, "0");

        assert!(fingerprint_matches_expected(full, full));
        assert!(fingerprint_matches_expected(&full_lower_colon, full));
        assert!(!fingerprint_matches_expected(&full[..8], full));
        assert!(!fingerprint_matches_expected(&full[..16], full));
        assert!(!fingerprint_matches_expected(&full[..63], full));
        assert!(!fingerprint_matches_expected(full, &full[..32]));
        assert!(!fingerprint_matches_expected("", full));
        assert!(!fingerprint_matches_expected(&wrong, full));
    }

    #[test]
    fn hud_log_reads_missing_and_valid_jsonl_with_latest_summary() {
        let dir = std::env::temp_dir().join(format!("piulink-hud-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("missing.jsonl");
        let absent = read_hud_log_file(&missing, 20);
        assert!(!absent.exists);
        assert!(absent.records.is_empty());
        assert!(absent.latest.is_none());

        let log_file = dir.join("stream-hud.jsonl");
        let content = concat!(
            "{\"ts_ms\":1000,\"width\":1920,\"height\":1080,\"codec\":\"H.264\",\"received_fps\":60.0,\"rendered_fps\":59.8,\"bitrate_mbps\":12.5,\"rtt_ms\":4,\"host_encode_ms\":2.1,\"avg_decode_ms\":1.4,\"queue_render_ms\":0.8}\n",
            "not valid json\n",
            "{\"ts_ms\":2000,\"width\":2560,\"height\":1440,\"codec\":\"HEVC\",\"received_fps\":119.5,\"rendered_fps\":119.2,\"bitrate_mbps\":35.4,\"rtt_ms\":2,\"host_encode_ms\":1.8,\"avg_decode_ms\":1.1,\"queue_render_ms\":0.5}\n"
        );
        std::fs::write(&log_file, content).unwrap();

        let data = read_hud_log_file(&log_file, 20);
        assert!(data.exists);
        assert_eq!(data.records.len(), 2);
        let latest = data.latest.expect("latest summary");
        assert_eq!(latest["width"], 2560);
        assert_eq!(latest["height"], 1440);
        assert_eq!(latest["codec"], "HEVC");
        assert_eq!(latest["received_fps"], 119.5);
        assert_eq!(latest["rendered_fps"], 119.2);
        assert_eq!(latest["bitrate_mbps"], 35.4);
        assert_eq!(latest["rtt_ms"], 2);
        assert_eq!(latest["host_encode_ms"], 1.8);
        assert_eq!(latest["avg_decode_ms"], 1.1);
        assert_eq!(latest["queue_render_ms"], 0.5);

        // Large file (> 128 KiB) exercises the tail-seek reader without reading from byte 0.
        let large_file = dir.join("stream-hud-large.jsonl");
        let mut large = String::with_capacity(180 * 1024);
        for i in 1..=900u64 {
            large.push_str(&format!(
                "{{\"ts_ms\":{},\"width\":2560,\"height\":1440,\"codec\":\"AV1\",\"received_fps\":60.0,\"rendered_fps\":60.0,\"bitrate_mbps\":25.0,\"rtt_ms\":3,\"host_encode_ms\":1.5,\"avg_decode_ms\":0.9,\"queue_render_ms\":0.4,\"pad\":\"{}\"}}\n",
                i * 1000,
                "x".repeat(80)
            ));
        }
        std::fs::write(&large_file, large).unwrap();
        let tail_data = read_hud_log_file(&large_file, 15);
        assert!(tail_data.exists);
        assert_eq!(tail_data.records.len(), 15);
        assert_eq!(tail_data.records.first().unwrap()["ts_ms"], 886_000);
        assert_eq!(tail_data.records.last().unwrap()["ts_ms"], 900_000);
        assert_eq!(tail_data.latest.unwrap()["ts_ms"], 900_000);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn error_warn_event_filter_keeps_only_errors_and_warnings_capped() {
        let mut events = Vec::new();
        for i in 0..30 {
            events.push(json!({ "time": i, "level": "info", "code": "stream.ok" }));
            events.push(json!({ "time": i, "level": if i % 2 == 0 { "error" } else { "warning" }, "code": "connect.failed" }));
        }
        let filtered = filter_error_warn_events(&events, 20);
        assert_eq!(filtered.len(), 20);
        assert_eq!(filtered.first().unwrap()["time"], 10);
        assert_eq!(filtered.last().unwrap()["time"], 29);
    }

    #[test]
    fn collect_stream_trace_files_matches_pid_and_rotated_files() {
        let dir = std::env::temp_dir().join(format!("piulink-trace-scan-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("stream-trace-1234.jsonl"), b"{\"fps\":60}\n").unwrap();
        std::fs::write(dir.join("stream-trace-1234.jsonl.1"), b"{\"fps\":59}\n").unwrap();
        std::fs::write(dir.join("unrelated.log"), b"ignored\n").unwrap();

        let scan = collect_stream_trace_files(&dir);
        assert_eq!(scan.file_count, 2);
        assert_eq!(scan.total_bytes, 22);
        assert!(scan
            .latest_path
            .as_ref()
            .is_some_and(|p| p.file_name().and_then(|n| n.to_str()) == Some("stream-trace-1234.jsonl")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn redact_bundle_json_scrubs_user_paths_and_public_ips() {
        let raw = json!({
            "path": r"C:\Users\Alice\AppData\Local\ATIPiu Labs\PiuLink Client\logs\stream-hud.jsonl",
            "note": "peer 8.8.8.8 token=supersecret12345 lan 192.168.1.10"
        });
        let clean = redact_bundle_json(raw);
        let path_str = clean["path"].as_str().unwrap();
        let note_str = clean["note"].as_str().unwrap();
        assert!(!path_str.contains("Alice"));
        assert!(path_str.contains("<USER>"));
        assert!(!note_str.contains("8.8.8.8"));
        assert!(!note_str.contains("supersecret12345"));
        assert!(note_str.contains("192.168.1.10"));
    }

    #[test]
    fn qos_probe_rejects_invalid_target_arguments() {
        assert!(matches!(
            qos_probe_cmd(&["a", "b"], true),
            Err(Error::Usage(_))
        ));
        assert!(matches!(
            qos_probe_cmd(&["-bad"], true),
            Err(Error::Usage(_))
        ));
        assert!(matches!(
            qos_probe_cmd(&["example.com:99999"], true),
            Err(Error::Usage(_))
        ));
    }

    #[test]
    fn doctor_health_findings_and_strict_exit_codes_classify_correctly() {
        // Fresh client with 0 saved hosts and no warnings/errors -> healthy (info finding only), exit 0.
        let (status, findings) = evaluate_doctor_health(0, None, &[]);
        assert_eq!(status, "healthy");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, "client.no_saved_hosts");
        assert_eq!(findings[0].severity, "info");
        assert_eq!(doctor_exit_code(status, true), 0);
        assert_eq!(doctor_exit_code(status, false), 0);

        // Elevated HUD metrics -> degraded, strict exit 4, non-strict exit 0.
        let degraded_hud = json!({
            "host_encode_ms": 9.5,
            "avg_decode_ms": 7.2,
            "queue_render_ms": 11.4,
            "rtt_ms": 42
        });
        let (status_deg, findings_deg) = evaluate_doctor_health(2, Some(&degraded_hud), &[]);
        assert_eq!(status_deg, "degraded");
        assert_eq!(findings_deg.len(), 4);
        assert!(findings_deg.iter().all(|f| f.severity == "warning"));
        assert_eq!(doctor_exit_code(status_deg, true), 4);
        assert_eq!(doctor_exit_code(status_deg, false), 0);

        // Error-level connection TLS/rejected event -> unhealthy, strict exit 3, non-strict exit 0.
        let err_events = vec![
            json!({ "level": "error", "code": "connect.tls_rejected" }),
            json!({ "level": "warning", "code": "decode.slow_frame" }),
        ];
        let (status_unhealthy, findings_unhealthy) =
            evaluate_doctor_health(1, None, &err_events);
        assert_eq!(status_unhealthy, "unhealthy");
        assert!(findings_unhealthy
            .iter()
            .any(|f| f.code == "events.connect_auth_or_tls" && f.severity == "error"));
        assert!(findings_unhealthy
            .iter()
            .any(|f| f.code == "events.stream_or_decoder" && f.severity == "warning"));
        assert_eq!(doctor_exit_code(status_unhealthy, true), 3);
        assert_eq!(doctor_exit_code(status_unhealthy, false), 0);
    }

    #[test]
    fn parse_invite_sanitized_validates_and_never_leaks_secret_material() {
        let room_head = "deadbeef";
        let room_tail = "0123456789abcdef0123456789abcdef0123456789abcdef01234567";
        let room = format!("{room_head}{room_tail}");
        assert_eq!(room.len(), 64);
        let host_key = "ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789";
        let access_secret = "9876543210FEDCBA9876543210FEDCBA9876543210FEDCBA9876543210FEDCBA";
        let host_id = "2ada6f80-d8de-4aa3-9dda-6d586923f155";
        let url = format!(
            "https://example.org:8443/piulink/join#{room}.{host_id}.{host_key}.{access_secret}.192.168.1.4:8046~100.105.52.18:8046~[fd00::7]:8046"
        );

        let parsed = parse_invite_sanitized(&url).expect("valid invite");
        assert_eq!(parsed["valid"], true);
        assert_eq!(parsed["serviceBase"], "https://example.org:8443/piulink/");
        assert_eq!(parsed["hostId"], host_id);
        assert_eq!(parsed["roomIdPrefix"], room_head);
        assert_eq!(parsed["hasHostKey"], true);
        assert_eq!(parsed["hasSecret"], true);
        assert_eq!(parsed["portHint"], 8046);
        assert_eq!(parsed["hintCount"], 3);

        let serialized = serde_json::to_string(&parsed).unwrap();
        assert!(
            !serialized.contains(room_tail),
            "remaining 56 chars of bearer room token must never appear in output"
        );
        assert!(
            !serialized.contains(host_key),
            "host_key must never appear in output"
        );
        assert!(
            !serialized.contains(access_secret),
            "access_secret must never appear in output"
        );

        let bad_url = format!("http://example.org/piulink/join#{room}.{host_id}.{host_key}.{access_secret}.");
        let err = parse_invite_sanitized(&bad_url).expect_err("http invite must fail");
        assert!(!err.contains(&room));
        assert!(!err.contains(host_key));
        assert!(!err.contains(access_secret));
    }

    #[test]
    fn route_recommendation_prefers_lowest_latency_direct_and_falls_back_to_invite() {
        let mk = |kind: &'static str,
                  net: &'static str,
                  addr: Option<&str>,
                  active: bool,
                  reachable: Option<bool>,
                  ms: Option<u64>| EvaluatedCandidate {
            snapshot: devices::routes::RouteCandidateSnapshot {
                id: None,
                label: "route".into(),
                kind,
                network_type: net,
                address: addr.map(str::to_owned),
                active,
                last_used: None,
            },
            probed: reachable.is_some(),
            reachable,
            latency_ms: ms,
            detail: None,
        };

        let cands = vec![
            mk("invite", "invite", None, true, None, None),
            mk("direct", "tailscale", Some("100.100.1.2"), false, Some(true), Some(28)),
            mk("direct", "lan_ipv4", Some("192.168.1.30"), false, Some(true), Some(3)),
        ];
        assert_eq!(
            select_recommended_route_index(&cands, true),
            Some((2, "lowest_latency_reachable_direct"))
        );
        assert_eq!(
            select_recommended_route_index(&cands, false),
            Some((0, "active_saved_route"))
        );

        let all_down = vec![
            mk("direct", "lan_ipv4", Some("192.168.1.30"), true, Some(false), None),
            mk("invite", "invite", None, false, None, None),
        ];
        assert_eq!(
            select_recommended_route_index(&all_down, true),
            Some((1, "direct_unreachable_fallback_to_invite"))
        );
    }

    #[test]
    fn persisted_prefs_options_apply_stream_flags_and_reject_ephemeral_flags() {
        let (updated, disp) = validate_persisted_prefs_options(
            StreamSettings::default(),
            None,
            &[
                "--codec",
                "hevc",
                "--hdr",
                "on",
                "--auto-bitrate",
                "quality",
                "--fps",
                "120",
                "--display-id",
                "virtual-1",
            ],
        )
        .unwrap();
        assert_eq!(updated.video_codec, "hevc");
        assert!(updated.enable_hdr);
        assert!(updated.auto_bitrate);
        assert_eq!(updated.auto_bitrate_preference, "quality");
        assert_eq!(updated.frames_per_second, 120);
        assert_eq!(disp.as_deref(), Some("virtual-1"));

        assert!(validate_persisted_prefs_options(StreamSettings::default(), None, &[]).is_err());
        assert!(validate_persisted_prefs_options(
            StreamSettings::default(),
            None,
            &["--password", "123456"]
        )
        .is_err());
        assert!(validate_persisted_prefs_options(
            StreamSettings::default(),
            None,
            &["--privacy", "on"]
        )
        .is_err());
    }
}
