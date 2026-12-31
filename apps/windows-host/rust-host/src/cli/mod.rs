//! CLI subcommand implementation embedded in `PiuLink.Host.exe` (invoked via `--cli`
//! from the thin `piulink-host.exe` console shim).

/// Returns `true` if `err` represents a closed downstream pipe
/// (POSIX `EPIPE` / Windows `ERROR_NO_DATA` = 232).
pub(super) fn is_broken_pipe(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::BrokenPipe || err.raw_os_error() == Some(232)
}

/// Writes `line` followed by `\n` to `writer`, tolerating `BrokenPipe` /
/// Windows `os error 232` instead of panicking like `println!`.
pub(super) fn write_line_broken_pipe_safe<W: std::io::Write>(
    writer: &mut W,
    line: &str,
) -> std::io::Result<()> {
    match writeln!(writer, "{line}") {
        Ok(()) => Ok(()),
        Err(err) if is_broken_pipe(&err) => Ok(()),
        Err(err) => Err(err),
    }
}

/// Safe `println!` replacement for CLI stdout that silently tolerates
/// `ErrorKind::BrokenPipe` and Windows `os error 232`.
pub(super) fn write_stdout_line(line: &str) {
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    let _ = write_line_broken_pipe_safe(&mut handle, line);
}

macro_rules! cli_println {
    () => {
        $crate::cli::write_stdout_line("")
    };
    ($($arg:tt)*) => {
        $crate::cli::write_stdout_line(&format!($($arg)*))
    };
}

mod config_cmds;
mod control;
mod displays;
mod health;
mod logs;

#[cfg(test)]
mod tests;

pub(crate) use displays::{build_displays_json, build_vdev_status_json, DisplaySummary};
pub(crate) use health::{
    build_check_report, build_doctor_report, build_port_json, build_summary_report,
    evaluate_health_findings, strict_health_exit_code, CheckReport, DoctorReport, HealthFinding,
    SummaryReport,
};
pub(crate) use logs::{build_logs_entries, build_stream_log_json, StreamLogSummary};

use anyhow::{bail, Result};
use piulink_host_core::config::HostConfig;
use piulink_host_core::local_access::DEFAULT_PIPE_NAME;

const HELP: &str = "\
PiuLink Host CLI for Windows (Pure Rust)

  piulink-host doctor [--strict-exit] [--json]
  piulink-host check [--strict-exit] [--json] [--pipe-name <name>]
  piulink-host status [--json] [--pipe-name <name>]
  piulink-host summary [--strict-exit] [--json] [--pipe-name <name>]
  piulink-host upload-logs [--dry-run] [--yes|-y] [--correlate <receipt_id>] [--description <text>] [--json]
  piulink-host displays [--lines <n>] [--json]
  piulink-host stream-log [--lines <n>] [--json]
  piulink-host lease [status|reset] [--json] [--pipe-name <name>]
  piulink-host prefs [show|set <key> <on|off>] [--json] [--pipe-name <name>]
  piulink-host invite <status|enable|rotate|disable> [--reveal] [--json] [--pipe-name <name>]
  piulink-host devices [list|revoke <fp>|remove <fp>] [--json] [--pipe-name <name>]
  piulink-host approvals [status|approve <id>|reject <id>] [--json] [--pipe-name <name>]
  piulink-host port [--json]
  piulink-host set-port <1024-65514|default>
  piulink-host end-stream [--json] [--pipe-name <name>]
  piulink-host repair-desktop [--json] [--pipe-name <name>]
  piulink-host recover-windows [--json] [--pipe-name <name>]
  piulink-host vdev [status|create-vdd|disable-vdd|install-vdd|install-mic] [--json] [--pipe-name <name>]
  piulink-host service [status|start|stop|restart|refresh] [--json] [--pipe-name <name>]
  piulink-host probe <host[:port]> [--json]
  piulink-host logs [--source <all|stream|host|prelogin|crash|recovery>] [--level <all|warn|error>] [--lines <n>] [--json]
  piulink-host mcp [--pipe-name <name>]
  piulink-host version [--json]
  piulink-host terminal-helper --pipe <name> --token <hex> [--shell <name>] [--cols N] [--rows M]
  piulink-host terminal-attach <id> --pipe <name> --token <hex>
";

pub(super) fn parse_lines_arg(
    args: &mut Vec<String>,
    default: usize,
    max: usize,
    as_json: bool,
) -> Result<Option<usize>> {
    match extract_flag_value(args, "--lines")? {
        Some(raw) => match raw.trim().parse::<usize>() {
            Ok(n) if n >= 1 => Ok(Some(n.min(max))),
            _ => {
                let err = format!("Invalid --lines value '{raw}': expected integer >= 1.");
                if as_json {
                    cli_println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({ "error": err }))?
                    );
                } else {
                    eprintln!("{err}");
                }
                Ok(None)
            }
        },
        None => Ok(Some(default)),
    }
}

pub(super) fn extract_flag_value(args: &mut Vec<String>, flag: &str) -> Result<Option<String>> {
    if let Some(idx) = args.iter().position(|a| a.eq_ignore_ascii_case(flag)) {
        args.remove(idx);
        if idx >= args.len() {
            bail!("{flag} requires a value");
        }
        return Ok(Some(args.remove(idx)));
    }
    Ok(None)
}

pub(super) fn take_bool_flag(args: &mut Vec<String>, flag: &str) -> bool {
    if let Some(idx) = args.iter().position(|a| a.eq_ignore_ascii_case(flag)) {
        args.remove(idx);
        true
    } else {
        false
    }
}

pub(super) fn emit_usage_error(msg: &str, as_json: bool) -> Result<u8> {
    if as_json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "error": msg }))?
        );
    } else {
        eprintln!("{msg}");
    }
    Ok(64)
}

fn is_stdin_console_tty() -> bool {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE};

    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return false;
    }
    let mut mode = 0u32;
    unsafe { GetConsoleMode(handle, &mut mode) != 0 }
}

#[cfg(not(windows))]
fn is_stdin_console_tty() -> bool {
    false
}

fn run_inner(raw_args: &[String], stdin_is_tty: bool) -> Result<u8> {
    let mut args: Vec<String> = raw_args.to_vec();
    let as_json = take_bool_flag(&mut args, "--json");
    let pipe_name = extract_flag_value(&mut args, "--pipe-name")?
        .unwrap_or_else(|| DEFAULT_PIPE_NAME.to_string());
    let data_dir = extract_flag_value(&mut args, "--data-dir")?.map(std::path::PathBuf::from);
    let explicit_data_dir = data_dir.is_some();
    let make_config = || match &data_dir {
        Some(dir) => HostConfig::new(dir.clone()),
        None => HostConfig::default(),
    };

    let cmd = args.first().map(String::as_str).unwrap_or("doctor");
    match cmd {
        "-h" | "--help" | "help" => {
            cli_println!("{HELP}");
            Ok(0)
        }
        "version" | "--version" | "-V" => {
            let ver = env!("CARGO_PKG_VERSION");
            if as_json {
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "name": "piulink-host",
                        "version": ver,
                        "platform": std::env::consts::OS,
                        "arch": std::env::consts::ARCH,
                    }))?
                );
            } else {
                cli_println!("piulink-host {ver} ({} {})", std::env::consts::OS, std::env::consts::ARCH);
            }
            Ok(0)
        }
        "doctor" => health::cmd_doctor(&mut args, as_json, &make_config(), explicit_data_dir),
        "check" => health::cmd_check(&mut args, as_json, &pipe_name, &make_config(), explicit_data_dir),
        "status" => health::cmd_status(as_json, &pipe_name, &make_config()),
        "port" => health::cmd_port(as_json, &make_config()),
        "set-port" => health::cmd_set_port(&args, as_json, &make_config()),
        "end-stream" => control::cmd_end_stream(as_json, &pipe_name),
        "repair-desktop" => control::cmd_repair_desktop(as_json, &pipe_name, &make_config()),
        "recover-windows" => control::cmd_recover_windows(as_json, &pipe_name, &make_config()),
        "vdev" => displays::cmd_vdev(&mut args, as_json, &pipe_name, &make_config(), explicit_data_dir),
        "service" => control::cmd_service(&args, as_json, &pipe_name, &make_config()),
        "probe" => health::cmd_probe(&args, as_json, &make_config()),
        "displays" => displays::cmd_displays(&mut args, as_json, &make_config()),
        "stream-log" => logs::cmd_stream_log(&mut args, as_json, &make_config(), explicit_data_dir),
        "summary" => health::cmd_summary(&mut args, as_json, &pipe_name, &make_config(), explicit_data_dir),
        "logs" => logs::cmd_logs(&mut args, as_json, &make_config(), explicit_data_dir),
        "upload-logs" => logs::cmd_upload_logs(&mut args, as_json, stdin_is_tty, &make_config(), explicit_data_dir),
        "lease" => control::cmd_lease(&args, as_json, &pipe_name, &make_config()),
        "prefs" => config_cmds::cmd_prefs(&mut args, as_json, &pipe_name, &make_config()),
        "invite" => config_cmds::cmd_invite(&mut args, as_json, &pipe_name, &make_config()),
        "devices" => config_cmds::cmd_devices(&args, as_json, &pipe_name, &make_config()),
        "approvals" => config_cmds::cmd_approvals(&args, as_json, &pipe_name, &make_config()),
        "mcp" => {
            let ctx = crate::mcp::McpContext {
                config: make_config(),
                pipe_name,
                explicit_data_dir,
            };
            crate::mcp::run_mcp_stdio(&ctx)
        }
        "terminal-helper" => crate::terminal::run_terminal_helper(&args[1..]),
        "terminal-attach" => crate::terminal::run_terminal_attach(&args[1..]),
        other => {
            if as_json {
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::json!({ "error": format!("Invalid command: {other}") })
                    )?
                );
            } else {
                eprintln!("Invalid command: {other}. Run `piulink-host --help`.");
            }
            Ok(64)
        }
    }
}

pub fn run_cli_with_tty(raw_args: &[String], stdin_is_tty: bool) -> u8 {
    let as_json = raw_args.iter().any(|a| a.eq_ignore_ascii_case("--json"));
    match run_inner(raw_args, stdin_is_tty) {
        Ok(code) => code,
        Err(err) => {
            if as_json {
                let _ = serde_json::to_string_pretty(&serde_json::json!({ "error": err.to_string() }))
                    .map(|s| write_stdout_line(&s));
            } else {
                eprintln!("{err}");
            }
            1
        }
    }
}

pub fn run_cli(raw_args: &[String]) -> u8 {
    run_cli_with_tty(raw_args, is_stdin_console_tty())
}

#[cfg(test)]
mod broken_pipe_tests {
    use super::{is_broken_pipe, write_line_broken_pipe_safe};

    struct FailingWriter(std::io::ErrorKind, Option<i32>);
    impl std::io::Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            if let Some(code) = self.1 {
                Err(std::io::Error::from_raw_os_error(code))
            } else {
                Err(std::io::Error::new(self.0, "simulated error"))
            }
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn broken_pipe_safe_stdout_swallows_broken_pipe_and_os_error_232() {
        assert!(is_broken_pipe(&std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "broken"
        )));
        assert!(is_broken_pipe(&std::io::Error::from_raw_os_error(232)));
        assert!(!is_broken_pipe(&std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "denied"
        )));

        let mut broken_pipe = FailingWriter(std::io::ErrorKind::BrokenPipe, None);
        assert!(write_line_broken_pipe_safe(&mut broken_pipe, "hello").is_ok());

        let mut win_232 = FailingWriter(std::io::ErrorKind::Other, Some(232));
        assert!(write_line_broken_pipe_safe(&mut win_232, "hello").is_ok());

        let mut denied = FailingWriter(std::io::ErrorKind::PermissionDenied, None);
        assert_eq!(
            write_line_broken_pipe_safe(&mut denied, "hello")
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::PermissionDenied
        );

        let mut buf = Vec::new();
        write_line_broken_pipe_safe(&mut buf, "ok-line").unwrap();
        assert_eq!(String::from_utf8(buf).unwrap(), "ok-line\n");
    }
}
