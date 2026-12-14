//! Pure-Rust PiuLink Linux Client CLI (`piulink-linux`, zero Qt).

use anyhow::{bail, Result};
use piulink_client_app::{
    parse_mac_address, send_wol, AudioConfigPref, FramePacingPref, StreamPrefs, VideoCodecPref,
    DEFAULT_WOL_PORT,
};
use piulink_linux_client::{
    authorize_and_connect_host, export_ui_bundle, fetch_companion_displays, host_primary_action,
    load_prefs, load_registry, parse_invite_link, probe_companion_fingerprint, run_diagnostics,
    save_host_record, save_prefs, save_registry, ClientPaths, HostPrimaryAction,
    DEFAULT_COMPANION_PORT,
};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Default)]
struct GlobalOpts {
    data_dir: Option<PathBuf>,
    json: bool,
}

fn print_help() {
    println!(
        "PiuLink Linux Client {VERSION} (Pure Rust · Zero Qt)\n\
         \n\
         Usage:\n\
           piulink-linux [GLOBAL OPTIONS] <COMMAND> [ARGS]\n\
         \n\
         Global Options:\n\
           --data-dir <dir>          Override client config directory\n\
           --json                    Structured JSON output\n\
           -h, --help                Show this help\n\
           --version                 Show version\n\
         \n\
         Commands:\n\
           hosts                     List saved PiuLink hosts\n\
           save-host                 Save or update a host (--uuid <id> --name <n> --address <ip> [--port <p>] [--mac <m>])\n\
           authorize-connect <uuid>  Authorize & connect a first-time host before app-list fetch ([--port <48011>])\n\
           remove-host <uuid>        Remove a saved host by UUID\n\
           wake <uuid-or-mac>        Send Wake-on-LAN magic packet ([--address <255.255.255.255>] [--port <9>])\n\
           probe <host>              Query Companion TCP Marker 0x02 host fingerprint ([--port <48011>])\n\
           displays <host>           Query Companion TCP Marker 0x03 display inventory ([--port <48011>])\n\
           prefs [show|set|reset]    View or update streaming preferences\n\
           diagnose                  Run Linux client diagnostics\n\
           parse-invite <url>        Validate and decode a PiuLink Host invite link\n\
           export-ui-bundle <dir>    Export shared Matte Glass HTML/CSS/i18n/SVG UI bundle ([--lang <tag>] [--theme <light|dark>])"
    );
}

fn parse_global(raw: &[String]) -> Result<(GlobalOpts, Vec<String>)> {
    let mut opts = GlobalOpts::default();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        match raw[i].as_str() {
            "--json" => opts.json = true,
            "--data-dir" => {
                i += 1;
                let Some(v) = raw.get(i) else {
                    bail!("--data-dir requires a path");
                };
                opts.data_dir = Some(PathBuf::from(v));
            }
            other => rest.push(other.to_string()),
        }
        i += 1;
    }
    Ok((opts, rest))
}

fn print_json<T: serde::Serialize>(val: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(val)?);
    Ok(())
}

fn run() -> Result<()> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let (opts, cmd) = parse_global(&raw)?;

    if cmd.is_empty() || matches!(cmd[0].as_str(), "-h" | "--help") {
        print_help();
        return Ok(());
    }
    if cmd[0] == "--version" {
        println!("{VERSION}");
        return Ok(());
    }

    let paths = ClientPaths::resolve(opts.data_dir);
    let slices: Vec<&str> = cmd.iter().map(String::as_str).collect();

    match slices.as_slice() {
        ["hosts"] => {
            let reg = load_registry(&paths)?;
            let list = reg.list();
            if opts.json {
                print_json(&list)?;
            } else if list.is_empty() {
                println!("No saved hosts.");
            } else {
                for h in list {
                    let action = match host_primary_action(h) {
                        HostPrimaryAction::AuthorizeAndConnect => "authorize-connect",
                        HostPrimaryAction::FetchAppsOrConnect => "ready",
                    };
                    println!(
                        "{}  {}  {}:{}  mac={}  action={}",
                        h.uuid,
                        h.name,
                        h.preferred_address().unwrap_or("-"),
                        h.http_port,
                        h.mac_address.as_deref().unwrap_or("-"),
                        action
                    );
                }
            }
        }
        ["save-host", rest @ ..] => {
            let mut uuid = None;
            let mut name = None;
            let mut address = None;
            let mut port = None;
            let mut mac = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--uuid" => {
                        i += 1;
                        uuid = rest.get(i).map(|s| (*s).to_string());
                    }
                    "--name" => {
                        i += 1;
                        name = rest.get(i).map(|s| (*s).to_string());
                    }
                    "--address" => {
                        i += 1;
                        address = rest.get(i).map(|s| (*s).to_string());
                    }
                    "--port" => {
                        i += 1;
                        port = Some(
                            rest.get(i)
                                .ok_or_else(|| anyhow::anyhow!("--port requires a value"))?
                                .parse::<u16>()?,
                        );
                    }
                    "--mac" => {
                        i += 1;
                        mac = rest.get(i).map(|s| (*s).to_string());
                    }
                    flag => bail!("Unknown save-host option: {flag}"),
                }
                i += 1;
            }
            let uuid = uuid.ok_or_else(|| anyhow::anyhow!("save-host requires --uuid"))?;
            let name = name.ok_or_else(|| anyhow::anyhow!("save-host requires --name"))?;
            let address = address.ok_or_else(|| anyhow::anyhow!("save-host requires --address"))?;
            let saved = save_host_record(&paths, &uuid, &name, &address, port, mac)?;
            print_json(&saved)?;
        }
        ["authorize-connect", uuid, rest @ ..] => {
            let port = parse_optional_port(rest, DEFAULT_COMPANION_PORT)?;
            let res = authorize_and_connect_host(&paths, uuid, port, Duration::from_secs(5))?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!(
                    "Authorized {} ({}) at {}:{} fp={} (ready for app list)",
                    res.name, res.uuid, res.host, res.companion_port, res.fingerprint
                );
            }
        }
        ["remove-host", uuid] => {
            let mut reg = load_registry(&paths)?;
            let removed = reg.remove(uuid).is_some();
            if removed {
                save_registry(&paths, &reg)?;
            }
            print_json(&serde_json::json!({ "uuid": uuid, "removed": removed }))?;
        }
        ["wake", target, rest @ ..] => {
            let mut broadcast = "255.255.255.255".to_string();
            let mut port = DEFAULT_WOL_PORT;
            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--address" => {
                        i += 1;
                        broadcast = rest
                            .get(i)
                            .ok_or_else(|| anyhow::anyhow!("--address requires an IP"))?
                            .to_string();
                    }
                    "--port" => {
                        i += 1;
                        port = rest
                            .get(i)
                            .ok_or_else(|| anyhow::anyhow!("--port requires a value"))?
                            .parse()?;
                    }
                    flag => bail!("Unknown wake option: {flag}"),
                }
                i += 1;
            }
            let mac = if parse_mac_address(target).is_ok() {
                (*target).to_string()
            } else {
                let reg = load_registry(&paths)?;
                reg.get_by_uuid(target)
                    .and_then(|c| c.mac_address.clone())
                    .ok_or_else(|| {
                        anyhow::anyhow!("No MAC address found for saved host UUID '{target}'")
                    })?
            };
            let bytes = send_wol(&mac, &broadcast, port)?;
            print_json(&serde_json::json!({
                "mac": mac,
                "address": broadcast,
                "port": port,
                "bytesSent": bytes,
            }))?;
        }
        ["probe", host, rest @ ..] => {
            let port = parse_optional_port(rest, DEFAULT_COMPANION_PORT)?;
            let res = probe_companion_fingerprint(host, port, Duration::from_secs(5))?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!("{}", res.fingerprint);
            }
        }
        ["displays", host, rest @ ..] => {
            let port = parse_optional_port(rest, DEFAULT_COMPANION_PORT)?;
            let inv = fetch_companion_displays(host, port, Duration::from_secs(5))?;
            if opts.json {
                print_json(&inv)?;
            } else {
                for d in &inv.displays {
                    println!(
                        "[{}] {} ({}) {}x{}@{}Hz primary={} selected={}",
                        d.capture_index,
                        d.device_id,
                        d.name,
                        d.width.unwrap_or(0),
                        d.height.unwrap_or(0),
                        d.refresh_rate.unwrap_or(0),
                        d.is_primary,
                        d.is_selected
                    );
                }
            }
        }
        ["prefs"] | ["prefs", "show"] => {
            let prefs = load_prefs(&paths)?;
            print_json(&prefs)?;
        }
        ["prefs", "reset"] => {
            let prefs = StreamPrefs::default();
            save_prefs(&paths, &prefs)?;
            print_json(&prefs)?;
        }
        ["prefs", "set", rest @ ..] => {
            let mut prefs = load_prefs(&paths)?;
            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--width" => {
                        i += 1;
                        prefs.width = next_arg(rest, i, "--width")?.parse()?;
                    }
                    "--height" => {
                        i += 1;
                        prefs.height = next_arg(rest, i, "--height")?.parse()?;
                    }
                    "--fps" => {
                        i += 1;
                        prefs.fps = next_arg(rest, i, "--fps")?.parse()?;
                    }
                    "--bitrate" => {
                        i += 1;
                        prefs.bitrate_kbps = next_arg(rest, i, "--bitrate")?.parse()?;
                    }
                    "--codec" => {
                        i += 1;
                        prefs.codec = match next_arg(rest, i, "--codec")?.to_ascii_lowercase().as_str() {
                            "h264" => VideoCodecPref::H264,
                            "hevc" | "h265" => VideoCodecPref::Hevc,
                            "av1" => VideoCodecPref::Av1,
                            "auto" => VideoCodecPref::Auto,
                            other => bail!("Unsupported codec: {other}"),
                        };
                    }
                    "--hdr" => {
                        i += 1;
                        prefs.hdr_enabled = matches!(
                            next_arg(rest, i, "--hdr")?.to_ascii_lowercase().as_str(),
                            "on" | "true" | "1"
                        );
                    }
                    "--audio" => {
                        i += 1;
                        prefs.audio_config = match next_arg(rest, i, "--audio")?.to_ascii_lowercase().as_str() {
                            "stereo" => AudioConfigPref::Stereo,
                            "5.1" | "surround51" => AudioConfigPref::Surround51,
                            "7.1" | "surround71" => AudioConfigPref::Surround71,
                            other => bail!("Unsupported audio config: {other}"),
                        };
                    }
                    "--pacing" => {
                        i += 1;
                        prefs.frame_pacing = match next_arg(rest, i, "--pacing")?.to_ascii_lowercase().as_str() {
                            "balanced" => FramePacingPref::Balanced,
                            "lowest-latency" | "low" => FramePacingPref::LowestLatency,
                            "smooth" | "smoothest" => FramePacingPref::SmoothestVideo,
                            other => bail!("Unsupported frame pacing: {other}"),
                        };
                    }
                    flag => bail!("Unknown prefs set option: {flag}"),
                }
                i += 1;
            }
            save_prefs(&paths, &prefs)?;
            print_json(&prefs)?;
        }
        ["diagnose"] => {
            let diag = run_diagnostics(&paths)?;
            print_json(&diag)?;
        }
        ["parse-invite", url] => {
            let parsed = parse_invite_link(url)?;
            print_json(&parsed)?;
        }
        ["export-ui-bundle", dir, rest @ ..] => {
            let mut lang = "zh-CN".to_string();
            let mut theme = "light".to_string();
            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--lang" => {
                        i += 1;
                        lang = next_arg(rest, i, "--lang")?.to_string();
                    }
                    "--theme" => {
                        i += 1;
                        theme = next_arg(rest, i, "--theme")?.to_string();
                    }
                    flag => bail!("Unknown export-ui-bundle option: {flag}"),
                }
                i += 1;
            }
            let manifest = export_ui_bundle(&PathBuf::from(dir), &lang, &theme)?;
            print_json(&manifest)?;
        }
        _ => {
            bail!("Unknown command: {}. Run with --help.", cmd.join(" "));
        }
    }

    Ok(())
}

fn next_arg<'a>(args: &'a [&'a str], idx: usize, flag: &str) -> Result<&'a str> {
    args.get(idx)
        .copied()
        .ok_or_else(|| anyhow::anyhow!("{flag} requires a value"))
}

fn parse_optional_port(rest: &[&str], default: u16) -> Result<u16> {
    let mut port = default;
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "--port" => {
                i += 1;
                port = next_arg(rest, i, "--port")?.parse()?;
            }
            flag => bail!("Unknown option: {flag}"),
        }
        i += 1;
    }
    Ok(port)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(1)
        }
    }
}
