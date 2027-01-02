mod diagnostics;
mod doctor_bundle;
mod routes;
mod stream_cmds;
mod telemetry;

#[cfg(test)]
mod tests;

pub(crate) use doctor_bundle::{build_bundle_json, doctor_report_json, DoctorFinding};
pub(crate) use routes::routes_report_json;
pub(crate) use stream_cmds::probe_report_json;
pub(crate) use telemetry::{hud_log_report_json, trace_log_report_json};

use diagnostics::{
    diagnose, logs_cmd, qos_probe_cmd, skill_cmd, status_cmd, stream_stats_cmd, tunnel_cmd,
    upload_logs, version_cmd,
};
use doctor_bundle::{bundle_cmd, doctor_cmd};
use routes::routes_cmd;
use stream_cmds::{parse_invite_cmd, play, prefs_cmd, probe, profile_id, resolve, save_host, stream_options};
use telemetry::{handle_trace_command, hud_log_cmd, trace_log_cmd};

use crate::{
    commands::{Action, Answer, Backend, Prompt, Reply, StreamSettings},
    devices::{self, cli as profiles, Endpoint},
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
    piulink version | --version | -V [--json]
                                             Show client CLI version and platform info
    piulink skill <show|status|install>      Inspect or install the AI diagnostic skill
    piulink mcp                              Run built-in read-only diagnostic MCP server over stdio

    <host> accepts a saved name, profile ID, network address, or quoted Host invitation.
    Stream options override the saved profile for this run (or persist via `piulink prefs set`).
      --resolution WIDTHxHEIGHT   --fps NUMBER   --bitrate KBPS   --display-id ID
      --display-mode windowed|fullscreen|borderless   --codec auto|h264|hevc|av1   --hdr on|off
      --auto-bitrate balanced|stable|quality
      --password PASSWORD   --password-stdin";
pub(super) const USAGE: &str = "Invalid command or arguments. Run piulink --help.";
pub(super) const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
pub(super) const MAX_TARGET_BYTES: usize = 16 * 1024;
static CANCEL: AtomicBool = AtomicBool::new(false);

#[derive(Serialize)]
pub(super) struct DiscoveredHost<'a> {
    name: &'a str,
    address: &'a str,
}

#[derive(Debug)]
pub(super) enum Error {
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
            if json_output {
                let _ = print_json(&json!({ "error": message }));
            } else {
                eprintln!("{message}");
            }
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
        ["version"] | ["--version"] | ["-V"] => {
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

pub(super) fn timespan(duration: Duration) -> String {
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

pub(super) fn protected_line(limit: usize, cancel: &AtomicBool) -> Result<Option<Zeroizing<String>>, Error> {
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

pub(super) fn read_protected_line(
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

pub(super) fn toggle(value: &str) -> Result<bool, String> {
    match value {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("Toggle values must be on or off.".into()),
    }
}

pub(super) fn number<T: FromStr>(value: &str, option: &str) -> Result<T, String> {
    if value.bytes().all(|byte| byte.is_ascii_digit()) {
        if let Ok(number) = value.parse() {
            return Ok(number);
        }
    }
    Err(format!("{option} requires a whole number."))
}

pub(super) fn print_list<T: Serialize>(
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

pub(super) fn print_json(value: &(impl Serialize + ?Sized)) -> Result<(), Error> {
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, value)
        .map_err(|error| Error::Operation(format!("Could not write JSON output ({error}).")))?;
    writeln!(stdout).map_err(output_error)
}

pub(super) fn outln(args: fmt::Arguments<'_>) -> Result<(), Error> {
    writeln!(io::stdout().lock(), "{args}").map_err(output_error)
}

pub(super) fn output_error(error: io::Error) -> Error {
    Error::Operation(format!("Could not write output ({error})."))
}

pub(super) fn exe_path() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("piulink.exe"))
}

