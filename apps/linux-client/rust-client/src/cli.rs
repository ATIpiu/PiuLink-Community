//! Shared CLI dispatcher for `piulink-linux` and `piulink-linux-client`.

use anyhow::{bail, Result};
use piulink_client_app::key_mapping::{parse_key_mapping_spec_strict, KeyMapPreset};
use piulink_client_app::{
    parse_mac_address, send_wol, AudioConfigPref, FramePacingPref, StreamPrefs, VideoCodecPref,
    DEFAULT_WOL_PORT,
};
use std::path::PathBuf;
use std::time::Duration;

use crate::{
    clipboard, companion, discovery, export_ui_bundle, files, find_host_record, gamestream,
    guard_app_list_fetch, host_primary_action, invite, ipc_server, launch_gui, load_prefs,
    load_registry, local_host, parse_invite_link, player::PlayerManager,
    probe_companion_fingerprint, remove_host_invite_url, rewrite_rtsp_url_for_tunnel,
    run_diagnostics, save_host_record, save_prefs, save_registry, ssh, ClientPaths,
    HostPrimaryAction, DEFAULT_COMPANION_PORT,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

static CLI_STREAM_CANCEL: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_cli_stream_signal(_sig: libc::c_int) {
    CLI_STREAM_CANCEL.store(true, Ordering::Relaxed);
}

#[cfg(unix)]
fn install_cli_stream_signal_handlers() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_cli_stream_signal as *const () as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = 0;
        let _ = libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
        let _ = libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
    }
}

#[cfg(not(unix))]
fn install_cli_stream_signal_handlers() {}

/// Returns `true` when `--json` appears as an active CLI flag (before `--`).
pub fn wants_json_output(raw: &[String]) -> bool {
    for arg in raw {
        if arg == "--" {
            break;
        }
        if arg == "--json" {
            return true;
        }
    }
    false
}

/// Formats and prints a top-level CLI error, emitting structured `{"error": "..."}` JSON
/// to stdout when `--json` was requested so JSON CLI callers never receive raw plaintext.
pub fn emit_cli_error(err: &anyhow::Error, json_mode: bool) {
    if json_mode {
        if let Ok(text) = serde_json::to_string_pretty(&serde_json::json!({
            "error": err.to_string(),
        })) {
            println!("{text}");
            return;
        }
    }
    eprintln!("error: {err}");
}

#[derive(Debug, Default)]
pub struct GlobalOpts {
    pub data_dir: Option<PathBuf>,
    pub json: bool,
}

pub fn print_help(bin_name: &str) {
    println!(
        "PiuLink Linux Client {VERSION} (Pure Rust · Linux Integrated Suite)\n\
         \n\
         Usage:\n\
           {bin_name} [GLOBAL OPTIONS] <COMMAND> [ARGS]\n\
         \n\
         Global Options:\n\
           --data-dir <dir>          Override client config directory\n\
           --json                    Structured JSON output\n\
           -h, --help                Show this help\n\
           --version                 Show version\n\
         \n\
         Commands:\n\
           gui [--smoke-gui] [--lang <tag>] [--theme <light|dark>]\n\
                                     Launch unified Matte Glass desktop GUI (GTK3 + WebKit2GTK)\n\
           discover                  Discover PiuLink / GameStream hosts on LAN ([--port <48989>] [--timeout-ms <1500>] [--save])\n\
           hosts                     List saved PiuLink hosts\n\
           save-host                 Save or update a host (--uuid <id> [--name <n>] --address <ip> [--port <p>] [--mac <m>])\n\
           authorize-connect <uuid>  Authorize & connect a first-time host ([--port <48011>] [--password-stdin] or PIULINK_ACCESS_PASSWORD)\n\
           pair <uuid>               Alias for authorize-connect\n\
           remove-host <uuid>        Remove a saved host by UUID\n\
           apps <uuid>               Fetch remote app list from an authorized host\n\
           launch <uuid> <app-id>    Negotiate and launch stream via piulink-linux-player ([--detach] [--replace-session] [--request-approval] [--title <t>] [--key-map <spec>] [--key-map-preset <none|auto|swap>] [--password-stdin] or PIULINK_ACCESS_PASSWORD)\n\
           stream <uuid> <app-id>    Alias for launch\n\
           quit <uuid>               Quit the currently running app on a paired host\n\
           wake <uuid-or-mac>        Send Wake-on-LAN magic packet ([--address <255.255.255.255>] [--port <9>])\n\
           probe <host>              Query Companion TCP Marker 0x02 host fingerprint (saved UUID, host[:port], or [ipv6]:port)\n\
           displays <host>           Query Companion display inventory via mTLS HTTP /v1/displays ([--port <48011>])\n\
           prefs [show|set|reset]    View or update streaming preferences\n\
           local-host [status|start|stop|mode <desktop|niri|headless>|invite <...>]\n\
                                     Control the built-in Linux Integrated Suite local host\n\
           ssh [list|add|remove|probe-host-key|trust-host-key|exec]\n\
                                     Manage SSH profiles, pin host keys, and run remote commands\n\
           files [list|send|cancel|clear]\n\
                                     Manage file transfer queue\n\
           clipboard [status|read|write <text>]\n\
                                     Inspect or sync Linux clipboard\n\
           diagnose                  Run Linux client & suite diagnostics\n\
           mcp                       Run built-in stdio MCP JSON-RPC 2.0 server (read-only diagnostic tools)\n\
           parse-invite <url>        Validate and decode a PiuLink Host invite link\n\
           p2p-stream <invite-url>   Force P2P tunnel via invite link and stream ([--port <47989>] [--password-stdin] [--headless-frames <N>])\n\
           export-ui-bundle <dir>    Export Matte Glass HTML/CSS/i18n/SVG UI bundle ([--lang <tag>] [--theme <light|dark>])"
    );
}

pub fn parse_global(raw: &[String]) -> Result<(GlobalOpts, Vec<String>)> {
    let mut opts = GlobalOpts::default();
    let mut rest = Vec::new();
    let mut i = 0;
    let mut after_double_dash = false;
    while i < raw.len() {
        if after_double_dash {
            rest.push(raw[i].clone());
            i += 1;
            continue;
        }
        match raw[i].as_str() {
            "--" => {
                after_double_dash = true;
                rest.push("--".to_string());
            }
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

fn has_unescaped_help_flag(cmd: &[String]) -> bool {
    for tok in cmd {
        if tok == "--" {
            break;
        }
        if matches!(tok.as_str(), "-h" | "--help") {
            return true;
        }
    }
    false
}

fn strip_double_dash_tokens(cmd: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(cmd.len());
    let mut stripped_first = false;
    for tok in cmd {
        if !stripped_first && tok == "--" {
            stripped_first = true;
            continue;
        }
        out.push(tok);
    }
    out
}

fn print_json<T: serde::Serialize>(val: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(val)?);
    Ok(())
}

pub fn run_cli(bin_name: &str, raw: &[String], default_to_gui: bool) -> Result<()> {
    let (opts, cmd) = parse_global(raw)?;

    if cmd.is_empty() {
        if default_to_gui {
            let paths = ClientPaths::resolve(opts.data_dir);
            // Auto-start local Linux host service in the background if installed and not yet running.
            std::thread::spawn(|| {
                let status = crate::local_host::inspect_local_host();
                if status.host_binary_found && !status.service_active && !status.companion_reachable
                {
                    let _ = crate::local_host::start_local_host_service();
                }
            });
            let _ = launch_gui(paths, None, None, false)?;
            return Ok(());
        }
        print_help(bin_name);
        return Ok(());
    }
    if has_unescaped_help_flag(&cmd) {
        print_help(bin_name);
        return Ok(());
    }
    if cmd[0] == "--version" || cmd[0] == "-V" {
        if cmd.len() > 1 {
            bail!("--version does not accept extra arguments: {}", cmd[1..].join(" "));
        }
        if opts.json {
            print_json(&serde_json::json!({ "version": VERSION }))?;
        } else {
            println!("{VERSION}");
        }
        return Ok(());
    }

    let cmd = strip_double_dash_tokens(cmd);
    if cmd.is_empty() {
        bail!("expected a command after --");
    }

    // Allow `piulink-linux-client --smoke-gui [--lang ...] [--theme ...]` directly without `gui` subcommand
    let normalized_cmd: Vec<String> = if default_to_gui && cmd[0].starts_with("--") {
        let mut v = vec!["gui".to_string()];
        v.extend(cmd.iter().cloned());
        v
    } else {
        cmd
    };

    let paths = ClientPaths::resolve(opts.data_dir);
    let slices: Vec<&str> = normalized_cmd.iter().map(String::as_str).collect();

    match slices.as_slice() {
        ["gui", rest @ ..] => {
            let mut smoke_gui = false;
            let mut verify_all_buttons = false;
            let mut lang = None;
            let mut theme = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--smoke-gui" => smoke_gui = true,
                    "--verify-all-buttons" => verify_all_buttons = true,
                    "--lang" => {
                        i += 1;
                        lang = Some(next_arg(rest, i, "--lang")?.to_string());
                    }
                    "--theme" => {
                        i += 1;
                        theme = Some(next_arg(rest, i, "--theme")?.to_string());
                    }
                    flag => bail!("Unknown gui option: {flag}"),
                }
                i += 1;
            }
            if let Some(ack) =
                crate::launch_gui_with_options(paths, lang, theme, smoke_gui, verify_all_buttons)?
            {
                let failed: Vec<_> = ack
                    .button_results
                    .as_ref()
                    .map(|list| {
                        list.iter()
                            .filter(|r| !r.get("ok").and_then(|v| v.as_bool()).unwrap_or(false))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                print_json(&serde_json::json!({
                    "smokeGui": if failed.is_empty() { "passed" } else { "failed" },
                    "failedButtons": failed.len(),
                    "ack": ack,
                }))?;
                if !failed.is_empty() {
                    bail!("{} UI button(s) failed interactive verification", failed.len());
                }
            }
        }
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
                        HostPrimaryAction::AuthorizeAndConnect => "pair",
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
        ["discover", rest @ ..] => {
            let mut port = 48989u16;
            let mut timeout_ms = 1500u64;
            let mut save_found = false;
            let mut include_self = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--port" => {
                        i += 1;
                        port = next_arg(rest, i, "--port")?.parse()?;
                    }
                    "--timeout-ms" => {
                        i += 1;
                        timeout_ms = next_arg(rest, i, "--timeout-ms")?.parse()?;
                    }
                    "--save" => save_found = true,
                    "--include-self" => include_self = true,
                    flag => bail!("Unknown discover option: {flag}"),
                }
                i += 1;
            }
            let reg = load_registry(&paths).ok();
            let found = discovery::discover_lan_hosts(
                &discovery::DiscoverOptions {
                    port,
                    timeout: Duration::from_millis(timeout_ms.clamp(200, 15_000)),
                    include_self,
                },
                reg.as_ref(),
            );
            if save_found {
                for h in &found {
                    let _ = crate::merge_host_record(
                        &paths,
                        &h.uuid,
                        &h.name,
                        &h.address,
                        Some(h.http_port),
                        h.mac_address.clone(),
                        false,
                    );
                }
            }
            if opts.json {
                print_json(&serde_json::json!({
                    "count": found.len(),
                    "saved": save_found,
                    "hosts": found,
                }))?;
            } else if found.is_empty() {
                println!("No LAN hosts discovered.");
            } else {
                for h in &found {
                    println!(
                        "{}  {}  {}:{}  mac={}  source={}  paired={}",
                        h.uuid,
                        h.name,
                        h.address,
                        h.http_port,
                        h.mac_address.as_deref().unwrap_or("-"),
                        h.source,
                        h.paired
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
                        port = Some(next_arg(rest, i, "--port")?.parse::<u16>()?);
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
            let name = name.unwrap_or_else(|| format!("Host-{uuid}"));
            let address = address.ok_or_else(|| anyhow::anyhow!("save-host requires --address"))?;
            let saved = save_host_record(&paths, &uuid, &name, &address, port, mac)?;
            print_json(&saved)?;
        }
        ["authorize-connect", uuid, rest @ ..] | ["pair", uuid, rest @ ..] => {
            let mut port = DEFAULT_COMPANION_PORT;
            let mut password_from_stdin = false;
            let mut invitation: Option<String> = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--port" => {
                        i += 1;
                        port = next_arg(rest, i, "--port")?.parse()?;
                    }
                    "--password-stdin" => {
                        password_from_stdin = true;
                    }
                    "--password" => {
                        bail!(
                            "--password via command-line argv is disabled to prevent /proc/<pid>/cmdline leaks; pass the password via --password-stdin or PIULINK_ACCESS_PASSWORD"
                        );
                    }
                    "--invitation" => {
                        i += 1;
                        invitation = Some(next_arg(rest, i, "--invitation")?.to_string());
                    }
                    flag => bail!("Unknown authorize-connect option: {flag}"),
                }
                i += 1;
            }
            let password = resolve_cli_access_password(password_from_stdin)?;
            let request_approval = password.is_none() && invitation.is_none();
            let res = crate::authorize_and_connect_host_with_options(
                &paths,
                uuid,
                port,
                password.as_deref(),
                invitation.as_deref(),
                request_approval,
                // Interactive host confirmation may take longer than a network probe.
                Duration::from_secs(if request_approval { 120 } else { 10 }),
            )?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!(
                    "status={} ready={} {} ({}) at {}:{} fp={}",
                    res.status,
                    res.ready_for_app_list,
                    res.name,
                    res.uuid,
                    res.host,
                    res.companion_port,
                    res.fingerprint
                );
            }
        }
        ["remove-host", uuid] => {
            let mut reg = load_registry(&paths)?;
            let removed = reg.remove(uuid).is_some();
            if removed {
                save_registry(&paths, &reg)?;
            }
            remove_host_invite_url(&paths, uuid);
            print_json(&serde_json::json!({ "uuid": uuid, "removed": removed }))?;
        }
        ["apps", uuid] => {
            let reg = load_registry(&paths)?;
            let rec = find_host_record(&reg, uuid, true)
                .ok_or_else(|| anyhow::anyhow!("saved host '{uuid}' not found"))?;
            guard_app_list_fetch(rec)?;
            let pinned_fp = crate::require_pinned_host_fp(rec)?;
            let host = rec
                .preferred_address()
                .ok_or_else(|| anyhow::anyhow!("saved host '{}' has no address", rec.uuid))?;
            let identity = gamestream::ClientIdentity::load_or_create(&paths.identity_dir())?;
            let apps = gamestream::fetch_app_list(
                host,
                rec.http_port,
                rec.https_port,
                &identity,
                Some(pinned_fp),
                Duration::from_secs(5),
            )?;
            if opts.json {
                print_json(&apps)?;
            } else {
                for a in &apps {
                    println!("{}  {}  hdr={}", a.id, a.title, a.is_hdr_supported);
                }
            }
        }
        ["launch", uuid, app_id_str, rest @ ..] | ["stream", uuid, app_id_str, rest @ ..] => {
            let app_id: u32 = app_id_str.parse()?;
            let mut title = "Desktop".to_string();
            let mut headless_frames: Option<u32> = None;
            let mut detach = false;
            let mut replace_session = false;
            let mut request_approval = false;
            let mut password_from_stdin = false;
            let mut cli_key_map: Option<String> = None;
            let mut cli_key_map_preset: Option<KeyMapPreset> = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--title" => {
                        i += 1;
                        title = next_arg(rest, i, "--title")?.to_string();
                    }
                    "--request-approval" => request_approval = true,
                    "--replace-session" => replace_session = true,
                    "--detach" => {
                        detach = true;
                    }
                    "--headless-frames" => {
                        i += 1;
                        let count: u32 = next_arg(rest, i, "--headless-frames")?.parse()?;
                        if count == 0 {
                            bail!("--headless-frames must be a positive integer (>= 1)");
                        }
                        headless_frames = Some(count);
                    }
                    "--key-map" => {
                        i += 1;
                        let raw = next_arg(rest, i, "--key-map")?;
                        parse_key_mapping_spec_strict(raw)
                            .map_err(|e| anyhow::anyhow!("Invalid --key-map: {e}"))?;
                        cli_key_map = Some(raw.to_string());
                    }
                    "--key-map-preset" => {
                        i += 1;
                        cli_key_map_preset = Some(
                            KeyMapPreset::parse_strict(next_arg(rest, i, "--key-map-preset")?)
                                .map_err(|e| anyhow::anyhow!("Invalid --key-map-preset: {e}"))?,
                        );
                    }
                    "--password-stdin" => {
                        password_from_stdin = true;
                    }
                    "--password" => {
                        bail!(
                            "--password via command-line argv is disabled to prevent /proc/<pid>/cmdline leaks; pass the password via --password-stdin or PIULINK_ACCESS_PASSWORD"
                        );
                    }
                    flag => bail!("Unknown launch option: {flag}"),
                }
                i += 1;
            }
            let password = resolve_cli_access_password(password_from_stdin)?;
            let reg = load_registry(&paths)?;
            let rec = find_host_record(&reg, uuid, true)
                .ok_or_else(|| anyhow::anyhow!("saved host '{uuid}' not found"))?;
            let host_uuid = rec.uuid.clone();
            let pinned_fp = crate::require_pinned_host_fp(rec)?;
            let host = rec
                .preferred_address()
                .ok_or_else(|| anyhow::anyhow!("saved host '{host_uuid}' has no address"))?;
            let prefs = rec.effective_stream_prefs(&load_prefs(&paths)?);
            let ui_prefs = crate::load_ui_prefs(&paths);
            let smart_super_screen = rec
                .smart_super_screen
                .unwrap_or(ui_prefs.smart_super_screen);
            let companion_port = rec.companion_port.unwrap_or(DEFAULT_COMPANION_PORT);
            let identity = gamestream::ClientIdentity::load_or_create(&paths.identity_dir())?;
            let dev_key = crate::device_access::DeviceKey::load_or_create(&paths.identity_dir())?;
            let access = crate::device_access::exchange_device_access(
                host, companion_port, &companion::fp_bytes_to_hex(&pinned_fp), &identity,
                &dev_key, password.as_deref(), None, request_approval,
                Duration::from_secs(if request_approval { 120 } else { 10 }),
            )?;
            if !access.authorized {
                bail!("Host did not authorize launch ({}). Use --request-approval for one-time access.", access.status);
            }
            let prepared_id = match access.launch_permit {
                Some(permit) => companion::prepare_display_with_takeover(
                    host, companion_port, &identity, pinned_fp,
                    prefs.preferred_display_id.as_deref(), smart_super_screen, &permit,
                    Duration::from_secs(10), replace_session,
                )?,
                None => None,
            };
            let mut cfg = gamestream::negotiate_stream_launch_with_takeover(
                host,
                rec.http_port,
                rec.https_port,
                app_id,
                &title,
                &prefs,
                None,
                &identity,
                Some(pinned_fp),
                prepared_id.as_deref(),
                Duration::from_secs(25),
                replace_session,
            )
            .map_err(|e| anyhow::anyhow!("negotiate_stream_launch failed for {host}: {e:#}"))?;
            cfg.smart_super_screen = smart_super_screen;
            cfg.privacy_screen = rec.privacy_screen.unwrap_or(ui_prefs.privacy_screen);
            cfg.lock_on_disconnect = rec.lock_on_disconnect.unwrap_or(ui_prefs.lock_on_disconnect);
            cfg.capture_system_keys = rec
                .capture_system_keys
                .unwrap_or(ui_prefs.capture_system_keys);
            let remote_is_macos = crate::infer_remote_is_macos(&rec.name, cfg.app_version.as_deref());
            cfg.key_map = crate::resolve_effective_key_map_spec(
                &ui_prefs,
                Some(&host_uuid),
                remote_is_macos,
                cli_key_map_preset,
                cli_key_map.as_deref(),
            );
            cfg.cursor_scale_percent =
                crate::clamp_cursor_scale_percent(ui_prefs.cursor_scale_percent);
            if let Some(frames) = headless_frames {
                let bin = crate::player::resolve_linux_player_binary()
                    .ok_or_else(|| anyhow::anyhow!("piulink-linux-player binary not found"))?;
                let mut cmd = std::process::Command::new(&bin);
                crate::player::tie_player_to_parent(&mut cmd);
                cmd.args([
                    "--stdin-config",
                    "--headless",
                    "--headless-frames",
                    &frames.to_string(),
                    "--timeout-secs",
                    "20",
                    "--json-stats",
                ]);
                if let Some(spec) = cfg.key_map.as_deref().filter(|s| !s.is_empty()) {
                    cmd.arg("--key-map").arg(spec);
                }
                cmd.arg("--cursor-scale")
                    .arg(cfg.cursor_scale_percent.to_string());
                let mut child = cmd.stdin(std::process::Stdio::piped()).spawn()?;
                if let Some(mut stdin) = child.stdin.take() {
                    use std::io::Write as _;
                    let json = serde_json::to_string(&cfg)?;
                    stdin.write_all(json.as_bytes())?;
                    stdin.write_all(b"\n")?;
                }
                let status = child.wait()?;
                if !status.success() {
                    bail!("piulink-linux-player exited with {status}");
                }
            } else if detach {
                let mgr = PlayerManager::new();
                let session = mgr.launch_detached(&cfg)?;
                print_json(&session)?;
            } else {
                CLI_STREAM_CANCEL.store(false, Ordering::Release);
                install_cli_stream_signal_handlers();
                let mgr = Arc::new(PlayerManager::new());
                ipc_server::wire_standalone_player_handlers(&mgr, paths.clone());
                let session = mgr.launch_for_prepared_host(&cfg, Some(host_uuid.clone()), prepared_id)?;
                ipc_server::push_remote_displays_snapshot_async(
                    Arc::clone(&mgr),
                    session.session_id.clone(),
                    host.to_string(),
                    companion_port,
                    identity,
                    pinned_fp,
                    prefs.preferred_display_id.clone(),
                    None,
                );
                let final_session = mgr
                    .wait_for_session(&session.session_id, &CLI_STREAM_CANCEL)?
                    .unwrap_or(session);
                print_json(&final_session)?;
                if let Some(code) = final_session.exit_code {
                    if code != 0 && !CLI_STREAM_CANCEL.load(Ordering::Acquire) {
                        bail!("piulink-linux-player exited with code {code}");
                    }
                }
            }
        }
        ["quit", uuid] => {
            let reg = load_registry(&paths)?;
            let rec = find_host_record(&reg, uuid, true)
                .ok_or_else(|| anyhow::anyhow!("saved host '{uuid}' not found"))?;
            let pinned_fp = crate::require_pinned_host_fp(rec)?;
            let host = rec
                .preferred_address()
                .ok_or_else(|| anyhow::anyhow!("saved host '{}' has no address", rec.uuid))?;
            let identity = gamestream::ClientIdentity::load_or_create(&paths.identity_dir())?;
            gamestream::quit_remote_app(
                host,
                rec.http_port,
                rec.https_port,
                &identity,
                Some(pinned_fp),
                Duration::from_secs(5),
            )?;
            print_json(&serde_json::json!({ "uuid": rec.uuid, "quit": true }))?;
        }
        ["wake", target, rest @ ..] => {
            let mut broadcast = "255.255.255.255".to_string();
            let mut port = DEFAULT_WOL_PORT;
            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--address" => {
                        i += 1;
                        broadcast = next_arg(rest, i, "--address")?.to_string();
                    }
                    "--port" => {
                        i += 1;
                        port = next_arg(rest, i, "--port")?.parse()?;
                    }
                    flag => bail!("Unknown wake option: {flag}"),
                }
                i += 1;
            }
            let mac = if parse_mac_address(target).is_ok() {
                (*target).to_string()
            } else {
                let reg = load_registry(&paths)?;
                find_host_record(&reg, target, true)
                    .and_then(|c| c.mac_address.clone())
                    .ok_or_else(|| {
                        anyhow::anyhow!("No MAC address found for saved host '{target}'")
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
            let explicit_port = parse_optional_port_opt(rest)?;
            let res = probe_companion_with_registry(Some(&paths), host, explicit_port)?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!("{}", res.fingerprint);
            }
        }
        ["displays", host, rest @ ..] => {
            let explicit_port = parse_optional_port_opt(rest)?;
            let reg = load_registry(&paths)?;
            let rec = find_host_record(&reg, host, true).ok_or_else(|| {
                anyhow::anyhow!("host '{host}' must be saved and authorized before querying displays")
            })?;
            let pinned_fp = crate::require_pinned_host_fp(rec)?;
            let addr = rec
                .preferred_address()
                .ok_or_else(|| anyhow::anyhow!("saved host '{}' has no address", rec.name))?;
            let (_, inline_port) = companion::parse_host_and_optional_port(host)
                .unwrap_or_else(|_| (host.to_string(), None));
            let port = explicit_port
                .or(inline_port)
                .or(rec.companion_port)
                .unwrap_or(DEFAULT_COMPANION_PORT);
            let id = gamestream::ClientIdentity::load_or_create(&paths.identity_dir())?;
            let inv = fetch_displays_with_fallback(
                addr,
                port,
                &id,
                pinned_fp,
                Duration::from_secs(5),
            )?;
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
            let mut ui_prefs = crate::load_ui_prefs(&paths);
            let mut ui_dirty = false;
            let mut host_scope: Option<String> = None;
            let mut key_map_preset_update: Option<KeyMapPreset> = None;
            let mut key_map_rules_update: Option<Vec<piulink_client_app::key_mapping::KeyMappingRule>> = None;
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
                        let raw = next_arg(rest, i, "--codec")?;
                        let normalized: String = raw
                            .chars()
                            .filter(|c| !matches!(c, '.' | '-' | '_' | ' ' | '\t'))
                            .map(|c| c.to_ascii_lowercase())
                            .collect();
                        prefs.codec = match normalized.as_str() {
                            "h264" | "avc" => VideoCodecPref::H264,
                            "hevc" | "h265" => VideoCodecPref::Hevc,
                            "av1" => VideoCodecPref::Av1,
                            "auto" => VideoCodecPref::Auto,
                            _ => bail!("Unsupported codec: {raw}"),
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
                    "--host" => {
                        i += 1;
                        host_scope = Some(next_arg(rest, i, "--host")?.trim().to_ascii_lowercase());
                    }
                    "--key-map-preset" => {
                        i += 1;
                        key_map_preset_update = Some(
                            KeyMapPreset::parse_strict(next_arg(rest, i, "--key-map-preset")?)
                                .map_err(|e| anyhow::anyhow!("Invalid --key-map-preset: {e}"))?,
                        );
                        ui_dirty = true;
                    }
                    "--key-map" => {
                        i += 1;
                        key_map_rules_update = Some(
                            parse_key_mapping_spec_strict(next_arg(rest, i, "--key-map")?)
                                .map_err(|e| anyhow::anyhow!("Invalid --key-map: {e}"))?,
                        );
                        ui_dirty = true;
                    }
                    "--cursor-scale" => {
                        i += 1;
                        let pct: u16 = next_arg(rest, i, "--cursor-scale")?
                            .parse()
                            .map_err(|_| anyhow::anyhow!("Invalid --cursor-scale (expected 1..=200)"))?;
                        ui_prefs.cursor_scale_percent = crate::clamp_cursor_scale_percent(pct);
                        ui_dirty = true;
                    }
                    flag => bail!("Unknown prefs set option: {flag}"),
                }
                i += 1;
            }
            if ui_dirty {
                if let Some(host_uuid) = host_scope.filter(|s| !s.is_empty()) {
                    let entry = ui_prefs.host_key_maps.entry(host_uuid).or_default();
                    if let Some(p) = key_map_preset_update {
                        entry.key_map_preset = Some(p);
                    }
                    if let Some(r) = key_map_rules_update {
                        entry.key_mappings = Some(r);
                    }
                } else {
                    if let Some(p) = key_map_preset_update {
                        ui_prefs.key_map_preset = p;
                    }
                    if let Some(r) = key_map_rules_update {
                        ui_prefs.key_mappings = r;
                    }
                }
                crate::save_ui_prefs(&paths, &ui_prefs)?;
            }
            save_prefs(&paths, &prefs)?;
            print_json(&prefs)?;
        }
        ["local-host"] | ["local-host", "status"] => {
            print_json(&local_host_status_json())?;
        }
        ["local-host", "status", "--show-secret"] | ["local-host", "status", "--reveal"] => {
            print_json(&local_host::inspect_local_host())?;
        }
        ["local-host", "start"] => {
            print_json(&local_host::start_local_host_service()?)?;
        }
        ["local-host", "stop"] => {
            print_json(&local_host::stop_local_host_service()?)?;
        }
        ["local-host", "mode", mode] => {
            print_json(&local_host::set_local_host_mode(mode)?)?;
        }
        ["local-host", "invite", "status", "--show-secret"]
        | ["local-host", "invite", "status", "--reveal"] => {
            print_json(&local_host::local_host_invite_action("status", None)?)?;
        }
        ["local-host", "invite", action] => {
            let mut res = local_host::local_host_invite_action(action, None)?;
            if *action == "status" {
                invite::redact_invite_secrets_in_json(&mut res);
            }
            print_json(&res)?;
        }
        ["local-host", "invite", action, arg] => {
            let mut res = local_host::local_host_invite_action(action, Some(arg))?;
            if *action == "status" {
                invite::redact_invite_secrets_in_json(&mut res);
            }
            print_json(&res)?;
        }
        ["local-host", "rotate-temp-password"] => {
            print_json(&local_host::rotate_local_host_temp_password()?)?;
        }
        ["ssh"] | ["ssh", "list"] => {
            print_json(&ssh::SshStore::load(&paths.ssh_file())?)?;
        }
        ["ssh", "add", name, user, host, rest @ ..] => {
            let port = parse_optional_port(rest, 22)?;
            let mut store = ssh::SshStore::load(&paths.ssh_file())?;
            let prof = store.upsert(
                None,
                (*name).to_string(),
                (*host).to_string(),
                port,
                (*user).to_string(),
                None,
            )?;
            store.save(&paths.ssh_file())?;
            print_json(&prof)?;
        }
        ["ssh", "remove", id] => {
            let mut store = ssh::SshStore::load(&paths.ssh_file())?;
            let removed = store.remove(id);
            if removed {
                store.save(&paths.ssh_file())?;
            }
            print_json(&serde_json::json!({ "id": id, "removed": removed }))?;
        }
        ["ssh", "probe-host-key", host, rest @ ..] => {
            let port = parse_optional_port(rest, 22)?;
            let info = ssh::probe_ssh_host_key(host, port)?;
            print_json(&info)?;
        }
        ["ssh", "trust-host-key", id, fingerprint] => {
            let mut store = ssh::SshStore::load(&paths.ssh_file())?;
            let prof = store
                .get_mut(id)
                .ok_or_else(|| anyhow::anyhow!("SSH profile '{id}' not found"))?;
            let info = ssh::confirm_and_pin_host_key(prof, &paths.ssh_known_hosts_file(), fingerprint)?;
            store.save(&paths.ssh_file())?;
            print_json(&info)?;
        }
        ["ssh", "exec", id, command] => {
            let store = ssh::SshStore::load(&paths.ssh_file())?;
            let prof = store
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("SSH profile '{id}' not found"))?;
            print_json(&ssh::run_ssh_command_pinned(
                prof,
                command,
                &paths.ssh_known_hosts_file(),
            )?)?;
        }
        ["files"] | ["files", "list"] => {
            print_json(&files::FileTransferStore::load(&paths.files_file())?)?;
        }
        ["files", "send", host_target, local_path, rest @ ..] => {
            let explicit_port = parse_optional_port_opt(rest)?;
            let local_file = PathBuf::from(local_path);
            let reg = load_registry(&paths)?;
            let rec = find_host_record(&reg, host_target, true).ok_or_else(|| {
                anyhow::anyhow!(
                    "saved host '{host_target}' not found; save and authorize the host first"
                )
            })?;
            let pinned_fp = crate::require_pinned_host_fp(rec)?;
            let addr = rec
                .preferred_address()
                .ok_or_else(|| anyhow::anyhow!("saved host '{}' has no address", rec.name))?;
            if local_host::is_self_host_address(addr) {
                bail!("不能向本机自身发起远程文件传输。");
            }
            let companion_port = explicit_port
                .or(rec.companion_port)
                .unwrap_or(DEFAULT_COMPANION_PORT);
            let identity = gamestream::ClientIdentity::load_or_create(&paths.identity_dir())?;

            let mut store = files::FileTransferStore::load(&paths.files_file())?;
            let item = store.enqueue_send(&rec.uuid, &local_file)?;
            store.mark_in_progress(&item.id);
            store.save(&paths.files_file())?;

            match companion::upload_transfer_file(
                addr,
                companion_port,
                &identity,
                pinned_fp,
                &local_file,
                Duration::from_secs(60),
            ) {
                Ok(uploaded) => {
                    store.mark_completed(&item.id, uploaded.size_bytes);
                    store.save(&paths.files_file())?;
                    let updated = store
                        .items
                        .iter()
                        .find(|i| i.id == item.id)
                        .cloned()
                        .unwrap_or(item);
                    print_json(&updated)?;
                }
                Err(err) => {
                    store.mark_failed(&item.id, err.to_string());
                    let _ = store.save(&paths.files_file());
                    return Err(err);
                }
            }
        }
        ["files", "cancel", id] => {
            let mut store = files::FileTransferStore::load(&paths.files_file())?;
            let ok = store.cancel(id);
            store.save(&paths.files_file())?;
            print_json(&serde_json::json!({ "id": id, "cancelled": ok }))?;
        }
        ["files", "clear"] => {
            let mut store = files::FileTransferStore::load(&paths.files_file())?;
            let cleared = store.clear_finished();
            store.save(&paths.files_file())?;
            print_json(&serde_json::json!({ "cleared": cleared }))?;
        }
        ["clipboard"] | ["clipboard", "status"] => {
            print_json(&clipboard::detect_clipboard_backend())?;
        }
        ["clipboard", "read"] => {
            print_json(&serde_json::json!({ "text": clipboard::read_clipboard_text()? }))?;
        }
        ["clipboard", "write", text] => {
            clipboard::write_clipboard_text(text)?;
            print_json(&serde_json::json!({ "ok": true }))?;
        }
        ["diagnose"] => {
            let diag = diagnose_report_json(&paths)?;
            print_json(&diag)?;
        }
        ["mcp"] => {
            crate::mcp::run_stdio_server(&paths)?;
        }
        ["parse-invite", url] => {
            let effective_url = if let Some(code) =
                piulink_tunnel::mobile_compat::normalize_remote_code(url)
            {
                let configured_servers = crate::load_rendezvous_servers(&paths);
                let resolved =
                    piulink_tunnel::mobile_compat::resolve_remote_code(&configured_servers, &code)
                        .map_err(|e| anyhow::anyhow!(e))?;
                resolved.invite_url
            } else {
                (*url).to_string()
            };
            let parsed = parse_invite_link(&effective_url)?;
            print_json(&parsed)?;
        }
        ["p2p-stream", url, rest @ ..] => {
            let mut http_port: Option<u16> = None;
            let mut password_from_stdin = false;
            let mut app_id_override: Option<u32> = None;
            let mut headless_frames: Option<u32> = None;
            let mut cli_key_map: Option<String> = None;
            let mut cli_key_map_preset: Option<KeyMapPreset> = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i] {
                    "--port" => {
                        i += 1;
                        http_port = Some(next_arg(rest, i, "--port")?.parse()?);
                    }
                    "--password-stdin" => {
                        password_from_stdin = true;
                    }
                    "--password" => {
                        bail!(
                            "--password via command-line argv is disabled to prevent /proc/<pid>/cmdline leaks; pass the password via --password-stdin or PIULINK_ACCESS_PASSWORD"
                        );
                    }
                    "--app-id" => {
                        i += 1;
                        app_id_override = Some(next_arg(rest, i, "--app-id")?.parse()?);
                    }
                    "--headless-frames" => {
                        i += 1;
                        let count: u32 = next_arg(rest, i, "--headless-frames")?.parse()?;
                        if count == 0 {
                            bail!("--headless-frames must be a positive integer (>= 1)");
                        }
                        headless_frames = Some(count);
                    }
                    "--key-map" => {
                        i += 1;
                        let raw = next_arg(rest, i, "--key-map")?;
                        parse_key_mapping_spec_strict(raw)
                            .map_err(|e| anyhow::anyhow!("Invalid --key-map: {e}"))?;
                        cli_key_map = Some(raw.to_string());
                    }
                    "--key-map-preset" => {
                        i += 1;
                        cli_key_map_preset = Some(
                            KeyMapPreset::parse_strict(next_arg(rest, i, "--key-map-preset")?)
                                .map_err(|e| anyhow::anyhow!("Invalid --key-map-preset: {e}"))?,
                        );
                    }
                    flag => bail!("Unknown p2p-stream option: {flag}"),
                }
                i += 1;
            }
            let password = resolve_cli_access_password(password_from_stdin)?;
            let configured_servers = crate::load_rendezvous_servers(&paths);
            let effective_url = if let Some(code) =
                piulink_tunnel::mobile_compat::normalize_remote_code(url)
            {
                let resolved =
                    piulink_tunnel::mobile_compat::resolve_remote_code(&configured_servers, &code)
                        .map_err(|e| anyhow::anyhow!(e))?;
                resolved.invite_url
            } else {
                (*url).to_string()
            };
            let parsed = parse_invite_link(&effective_url)?;
            let http_port = http_port
                .or_else(|| crate::invite::best_local_hint(&parsed).and_then(|(_, hint_port)| hint_port))
                .unwrap_or(piulink_client_core::GAMESTREAM_PORT);
            let https_port = http_port.saturating_sub(5);
            let identity = gamestream::ClientIdentity::load_or_create(&paths.identity_dir())?;
            let dev_key = crate::device_access::DeviceKey::load_or_create(&paths.identity_dir())?;

            let tunnel = crate::p2p_tunnel::connect_p2p_invite_with_servers(
                &parsed,
                &identity,
                &configured_servers,
            )?;
            let addr = tunnel.local_address.to_string();
            let mapped_companion = tunnel.session.local_tcp_port(DEFAULT_COMPANION_PORT);
            let mapped_http = tunnel.session.local_tcp_port(http_port);
            let mapped_https = tunnel.session.local_tcp_port(https_port);
            eprintln!(
                "P2P tunnel established via {}: local={addr} lease={} alive={} ports=({mapped_http},{mapped_https},{mapped_companion})",
                tunnel.service_base,
                tunnel.lease_id,
                tunnel.session.alive()
            );

            // 1. Companion 0x02 fingerprint probe over the encrypted P2P tunnel (authenticated by invite.host_key)
            let probe = probe_companion_fingerprint(&addr, mapped_companion, Duration::from_secs(8))?;
            let p2p_pinned_fp = access_pin_from_probe_or_invite(&probe.fingerprint, parsed.host_key.as_deref())?;
            // 2. Marker 0x01 device access over P2P tunnel (password or invite accessSecret)
            let invite_secret_b64 = parsed.access_secret.as_deref().and_then(|hex| {
                if hex.len() == 64 {
                    let bytes: Option<Vec<u8>> = (0..32)
                        .map(|j| u8::from_str_radix(&hex[j * 2..j * 2 + 2], 16).ok())
                        .collect();
                    bytes.map(|b| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b))
                } else {
                    None
                }
            });
            let access = crate::device_access::exchange_device_access(
                &addr,
                mapped_companion,
                &probe.fingerprint,
                &identity,
                &dev_key,
                password.as_deref(),
                invite_secret_b64.as_deref(),
                false,
                Duration::from_secs(10),
            )?;
            if !access.authorized {
                bail!("P2P Marker 0x01 authorization not granted: status={}", access.status);
            }

            // 3. Fetch displays & app list over P2P tunnel using pinned TLS
            let apps = gamestream::fetch_app_list(
                &addr,
                mapped_http,
                mapped_https,
                &identity,
                Some(p2p_pinned_fp),
                Duration::from_secs(8),
            )?;
            let chosen_app = app_id_override
                .and_then(|id| apps.iter().find(|a| a.id == id))
                .or_else(|| apps.iter().find(|a| a.title.eq_ignore_ascii_case("Desktop")))
                .or_else(|| apps.first())
                .ok_or_else(|| anyhow::anyhow!("remote host returned empty app list over P2P"))?;

            let prefs = load_prefs(&paths)?;
            let ui_prefs = crate::load_ui_prefs(&paths);
            let prepared_id = match access.launch_permit {
                Some(permit) => companion::prepare_display_with_permit(
                    &addr, mapped_companion, &identity, p2p_pinned_fp,
                    prefs.preferred_display_id.as_deref(), ui_prefs.smart_super_screen, &permit,
                    Duration::from_secs(10),
                )?,
                None => None,
            };

            let mut cfg = gamestream::negotiate_stream_launch(
                &addr,
                mapped_http,
                mapped_https,
                chosen_app.id,
                &chosen_app.title,
                &prefs,
                &identity,
                Some(p2p_pinned_fp),
                prepared_id.as_deref(),
                Duration::from_secs(10),
            )?;
            cfg.rtsp_url = rewrite_rtsp_url_for_tunnel(&cfg.rtsp_url, &addr, |p| {
                tunnel.session.local_tcp_port(p)
            });
            let remote_is_macos =
                crate::infer_remote_is_macos(&parsed.host_id, cfg.app_version.as_deref());
            cfg.key_map = crate::resolve_effective_key_map_spec(
                &ui_prefs,
                Some(&parsed.host_id),
                remote_is_macos,
                cli_key_map_preset,
                cli_key_map.as_deref(),
            );
            cfg.cursor_scale_percent =
                crate::clamp_cursor_scale_percent(ui_prefs.cursor_scale_percent);

            if let Some(frames) = headless_frames {
                let bin = crate::player::resolve_linux_player_binary()
                    .ok_or_else(|| anyhow::anyhow!("piulink-linux-player binary not found"))?;
                let mut cmd = std::process::Command::new(&bin);
                cmd.args([
                    "--stdin-config",
                    "--headless",
                    "--headless-frames",
                    &frames.to_string(),
                    "--timeout-secs",
                    "25",
                    "--json-stats",
                ]);
                if let Some(spec) = cfg.key_map.as_deref().filter(|s| !s.is_empty()) {
                    cmd.arg("--key-map").arg(spec);
                }
                cmd.arg("--cursor-scale")
                    .arg(cfg.cursor_scale_percent.to_string());
                let mut child = cmd.stdin(std::process::Stdio::piped()).spawn()?;
                if let Some(mut stdin) = child.stdin.take() {
                    use std::io::Write as _;
                    let json = serde_json::to_string(&cfg)?;
                    stdin.write_all(json.as_bytes())?;
                    stdin.write_all(b"\n")?;
                }
                let status = child.wait()?;
                let _ = gamestream::quit_remote_app(
                    &addr,
                    mapped_http,
                    mapped_https,
                    &identity,
                    Some(p2p_pinned_fp),
                    Duration::from_secs(5),
                );
                if !status.success() {
                    bail!("piulink-linux-player over P2P exited with {status}");
                }
            } else {
                print_json(&serde_json::json!({
                    "p2pTunnel": addr,
                    "leaseId": tunnel.lease_id,
                    "fingerprint": probe.fingerprint,
                    "accessStatus": access.status,
                    "apps": apps,
                    "rtspUrl": cfg.rtsp_url,
                }))?;
                let _ = gamestream::quit_remote_app(
                    &addr,
                    mapped_http,
                    mapped_https,
                    &identity,
                    Some(p2p_pinned_fp),
                    Duration::from_secs(5),
                );
            }
            drop(tunnel);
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
            bail!(
                "Unknown command: {}. Run with --help.",
                normalized_cmd.join(" ")
            );
        }
    }

    Ok(())
}

fn access_pin_from_probe_or_invite(
    probe_hex: &str,
    invite_host_key: Option<&str>,
) -> Result<[u8; 32]> {
    if let Some(fp) = gamestream::parse_hex_fingerprint(probe_hex) {
        return Ok(fp);
    }
    if let Some(hk) = invite_host_key {
        if let Some(fp) = gamestream::parse_hex_fingerprint(hk) {
            return Ok(fp);
        }
    }
    bail!("missing valid 64-hex TLS fingerprint pin for P2P host")
}

fn resolve_cli_access_password(from_stdin: bool) -> Result<Option<String>> {
    if from_stdin {
        use std::io::BufRead as _;
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        let trimmed = line.trim_end_matches(['\r', '\n']).to_string();
        if trimmed.is_empty() {
            bail!("--password-stdin expected a non-empty password on stdin");
        }
        return Ok(Some(trimmed));
    }
    Ok(std::env::var("PIULINK_ACCESS_PASSWORD")
        .ok()
        .filter(|s| !s.is_empty()))
}

fn next_arg<'a>(args: &'a [&'a str], idx: usize, flag: &str) -> Result<&'a str> {
    args.get(idx)
        .copied()
        .ok_or_else(|| anyhow::anyhow!("{flag} requires a value"))
}

fn parse_optional_port_opt(rest: &[&str]) -> Result<Option<u16>> {
    let mut port = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "--port" => {
                i += 1;
                let p: u16 = next_arg(rest, i, "--port")?.parse()?;
                if p == 0 {
                    bail!("--port must be between 1 and 65535");
                }
                port = Some(p);
            }
            flag => bail!("Unknown option: {flag}"),
        }
        i += 1;
    }
    Ok(port)
}

fn parse_optional_port(rest: &[&str], default: u16) -> Result<u16> {
    Ok(parse_optional_port_opt(rest)?.unwrap_or(default))
}

pub fn diagnose_report_json(paths: &ClientPaths) -> Result<serde_json::Value> {
    let diag = run_diagnostics(paths)?;
    Ok(serde_json::to_value(diag)?)
}

pub fn hosts_report_json(paths: &ClientPaths) -> Result<serde_json::Value> {
    let reg = load_registry(paths)?;
    let hosts: Vec<serde_json::Value> = reg
        .list()
        .iter()
        .map(|h| {
            let action = match host_primary_action(h) {
                HostPrimaryAction::AuthorizeAndConnect => "authorize-connect",
                HostPrimaryAction::FetchAppsOrConnect => "ready",
            };
            serde_json::json!({
                "uuid": h.uuid,
                "name": h.name,
                "address": h.preferred_address(),
                "httpPort": h.http_port,
                "httpsPort": h.https_port,
                "companionPort": h.companion_port.unwrap_or(DEFAULT_COMPANION_PORT),
                "macAddress": h.mac_address,
                "pairState": h.pair_state,
                "action": action,
                "hasPinnedCert": h.server_cert_pem.is_some(),
            })
        })
        .collect();
    Ok(serde_json::json!({ "count": hosts.len(), "hosts": hosts }))
}

pub fn prefs_report_json(paths: &ClientPaths) -> Result<serde_json::Value> {
    let prefs = load_prefs(paths)?;
    Ok(serde_json::to_value(prefs)?)
}

pub fn local_host_status_json() -> serde_json::Value {
    let mut val = serde_json::to_value(local_host::inspect_local_host())
        .unwrap_or_else(|_| serde_json::json!({}));
    invite::redact_invite_secrets_in_json(&mut val);
    val
}

pub fn clipboard_status_json() -> serde_json::Value {
    serde_json::to_value(clipboard::detect_clipboard_backend())
        .unwrap_or_else(|_| serde_json::json!({}))
}

pub fn discover_report_json(
    paths: &ClientPaths,
    port: u16,
    timeout_ms: u64,
    include_self: bool,
) -> Result<serde_json::Value> {
    let reg = load_registry(paths).ok();
    let found = discovery::discover_lan_hosts(
        &discovery::DiscoverOptions {
            port,
            timeout: Duration::from_millis(timeout_ms.clamp(200, 15_000)),
            include_self,
        },
        reg.as_ref(),
    );
    Ok(serde_json::json!({
        "count": found.len(),
        "hosts": found,
    }))
}

fn probe_companion_with_registry(
    paths: Option<&ClientPaths>,
    raw_host: &str,
    explicit_port: Option<u16>,
) -> Result<crate::CompanionProbeResult> {
    let (parsed_host, inline_port) = companion::parse_host_and_optional_port(raw_host)?;
    let mut target_host = parsed_host.clone();
    let mut target_port = explicit_port.or(inline_port).unwrap_or(DEFAULT_COMPANION_PORT);

    if let Some(p) = paths {
        if let Ok(reg) = load_registry(p) {
            if let Some(rec) = find_host_record(&reg, &parsed_host, true) {
                if let Some(addr) = rec.preferred_address() {
                    target_host = addr.to_string();
                }
                if explicit_port.is_none() && inline_port.is_none() {
                    target_port = rec.companion_port.unwrap_or(DEFAULT_COMPANION_PORT);
                }
            }
        }
    }

    probe_companion_fingerprint(&target_host, target_port, Duration::from_secs(5))
}

pub fn probe_report_json_with_paths(
    paths: Option<&ClientPaths>,
    host: &str,
    explicit_port: Option<u16>,
) -> Result<serde_json::Value> {
    let res = probe_companion_with_registry(paths, host, explicit_port)?;
    Ok(serde_json::to_value(res)?)
}

pub fn probe_report_json(host: &str, port: u16) -> Result<serde_json::Value> {
    let explicit = (port != DEFAULT_COMPANION_PORT).then_some(port);
    probe_report_json_with_paths(None, host, explicit)
}

fn fetch_displays_with_fallback(
    addr: &str,
    port: u16,
    id: &gamestream::ClientIdentity,
    pinned_fp: [u8; 32],
    timeout: Duration,
) -> Result<piulink_client_app::CompanionInventory> {
    companion::fetch_companion_displays_prefer_http_mtls(addr, port, id, pinned_fp, timeout)
}

pub fn displays_report_json(paths: &ClientPaths, host: &str, port: u16) -> Result<serde_json::Value> {
    let reg = load_registry(paths)?;
    let rec = find_host_record(&reg, host, true)
        .ok_or_else(|| anyhow::anyhow!("host '{host}' must be saved and authorized before querying displays"))?;
    let pinned_fp = crate::require_pinned_host_fp(rec)?;
    let addr = rec
        .preferred_address()
        .ok_or_else(|| anyhow::anyhow!("saved host '{}' has no address", rec.name))?;
    let (_, inline_port) =
        companion::parse_host_and_optional_port(host).unwrap_or_else(|_| (host.to_string(), None));
    let effective_port = if port != DEFAULT_COMPANION_PORT {
        port
    } else {
        inline_port
            .or(rec.companion_port)
            .unwrap_or(DEFAULT_COMPANION_PORT)
    };
    let id = gamestream::ClientIdentity::load_or_create(&paths.identity_dir())?;
    let inv = fetch_displays_with_fallback(addr, effective_port, &id, pinned_fp, Duration::from_secs(5))?;
    Ok(serde_json::to_value(inv)?)
}

pub fn apps_report_json(paths: &ClientPaths, uuid: &str) -> Result<serde_json::Value> {
    let reg = load_registry(paths)?;
    let rec = find_host_record(&reg, uuid, true)
        .ok_or_else(|| anyhow::anyhow!("saved host '{uuid}' not found"))?;
    guard_app_list_fetch(rec)?;
    let pinned_fp = crate::require_pinned_host_fp(rec)?;
    let host = rec
        .preferred_address()
        .ok_or_else(|| anyhow::anyhow!("saved host '{}' has no address", rec.uuid))?;
    let identity = gamestream::ClientIdentity::load_or_create(&paths.identity_dir())?;
    let apps = gamestream::fetch_app_list(
        host,
        rec.http_port,
        rec.https_port,
        &identity,
        Some(pinned_fp),
        Duration::from_secs(5),
    )?;
    Ok(serde_json::json!({ "uuid": rec.uuid, "count": apps.len(), "apps": apps }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_rejects_plaintext_password_argv_flag() {
        for cmd in [
            vec![
                "authorize-connect".to_string(),
                "host-1".to_string(),
                "--password".to_string(),
                "secret1234".to_string(),
            ],
            vec![
                "launch".to_string(),
                "host-1".to_string(),
                "1".to_string(),
                "--password".to_string(),
                "secret1234".to_string(),
            ],
            vec![
                "p2p-stream".to_string(),
                "https://atipiu.org:8443/piulink/join#test".to_string(),
                "--password".to_string(),
                "secret1234".to_string(),
            ],
        ] {
            let err = run_cli("piulink-linux", &cmd, false).unwrap_err();
            assert!(
                err.to_string().contains("/proc/<pid>/cmdline"),
                "expected argv password rejection error, got: {err}"
            );
        }
    }

    #[test]
    fn subcommand_help_intercepts_before_mutating_state_and_probe_blocks_invite_secrets() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let dir = std::env::temp_dir().join(format!(
            "piulink-cli-safety-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let paths = ClientPaths::resolve(Some(dir.clone()));

        // Save a host named "--help" to prove `remove-host --help` never deletes it!
        save_host_record(&paths, "--help", "HelpTrap", "192.168.1.250", None, None).unwrap();
        run_cli(
            "piulink-linux",
            &[
                "--data-dir".into(),
                dir.to_string_lossy().into_owned(),
                "remove-host".into(),
                "--help".into(),
            ],
            false,
        )
        .unwrap();
        assert!(
            load_registry(&paths).unwrap().get_by_uuid("--help").is_some(),
            "remove-host --help must display help without mutating hosts.json"
        );

        // `probe --help` must succeed cleanly with zero DNS lookup
        run_cli("piulink-linux", &["probe".into(), "--help".into()], false).unwrap();

        // `probe` with raw invite URL must fail without echoing the secret fragment
        let secret_err = run_cli(
            "piulink-linux",
            &[
                "--data-dir".into(),
                dir.to_string_lossy().into_owned(),
                "probe".into(),
                "https://47.93.41.226:8443/piulink/join#TOP_SECRET_TOKEN_XYZ".into(),
            ],
            false,
        )
        .unwrap_err();
        assert!(
            !secret_err.to_string().contains("TOP_SECRET_TOKEN_XYZ"),
            "CLI probe must never leak raw invite secret: {secret_err}"
        );

        // `probe <saved-uuid>` and `probe 127.0.0.1:<port>` both resolve and succeed!
        let fp = "EF".repeat(32);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let fp_srv = fp.clone();
        let srv = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut s, _) = listener.accept().unwrap();
                let mut m = [0u8; 1];
                s.read_exact(&mut m).unwrap();
                assert_eq!(m[0], crate::MARKER_FINGERPRINT);
                s.write_all(fp_srv.as_bytes()).unwrap();
            }
        });

        let mut saved = save_host_record(&paths, "5090-48989", "Win5090", "127.0.0.1", None, None).unwrap();
        saved.companion_port = Some(port);
        let mut reg = load_registry(&paths).unwrap();
        reg.upsert(saved).unwrap();
        save_registry(&paths, &reg).unwrap();

        let by_uuid = probe_report_json_with_paths(Some(&paths), "5090-48989", None).unwrap();
        assert_eq!(by_uuid["fingerprint"], fp);
        assert_eq!(by_uuid["port"], port);

        let by_host_port =
            probe_report_json_with_paths(Some(&paths), &format!("127.0.0.1:{port}"), None).unwrap();
        assert_eq!(by_host_port["fingerprint"], fp);
        assert_eq!(by_host_port["port"], port);

        srv.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_rejects_invalid_key_map_preset_and_spec_loudly() {
        for cmd in [
            vec![
                "prefs".to_string(),
                "set".to_string(),
                "--key-map-preset".to_string(),
                "swpa".to_string(),
            ],
            vec![
                "launch".to_string(),
                "host-1".to_string(),
                "1".to_string(),
                "--key-map-preset".to_string(),
                "auto_typo".to_string(),
            ],
            vec![
                "launch".to_string(),
                "host-1".to_string(),
                "1".to_string(),
                "--key-map".to_string(),
                "not_a_rule".to_string(),
            ],
            vec![
                "p2p-stream".to_string(),
                "https://atipiu.org:8443/piulink/join#test".to_string(),
                "--key-map-preset".to_string(),
                "invalid_preset".to_string(),
            ],
            vec![
                "p2p-stream".to_string(),
                "https://atipiu.org:8443/piulink/join#test".to_string(),
                "--key-map".to_string(),
                "999=1".to_string(),
            ],
        ] {
            let err = run_cli("piulink-linux", &cmd, false).unwrap_err();
            let msg = err.to_string();
            assert!(
                msg.contains("Invalid --key-map"),
                "expected strict key-map error for {cmd:?}, got: {msg}"
            );
        }
    }
}
