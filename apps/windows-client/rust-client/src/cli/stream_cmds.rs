use super::{
    doctor_bundle::redact_bundle_json, exe_path, number, outln, print_json, protected_line,
    read_protected_line, timespan, toggle, Error, MAX_TARGET_BYTES, PROBE_TIMEOUT, USAGE,
};
use crate::{
    commands::{Action, Answer, Backend, Prompt, Reply, StreamSettings},
    devices::{self, cli as profiles, Endpoint, Invite},
    invite, native_session, settings, stream,
};
use serde_json::json;
use std::{
    io::{self, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub(super) fn profile_id(input: &str) -> Result<Uuid, Error> {
    input.trim().parse().map_err(|_| Error::Usage(USAGE.into()))
}

pub(super) fn resolve(
    target: profiles::Target,
    cancel: &AtomicBool,
) -> Result<(String, Option<invite::Route>), Error> {
    devices::resolve_metadata(target.metadata, cancel).map_err(Into::into)
}

pub(super) fn save_host(name: &str, json_output: bool, cancel: &AtomicBool) -> Result<(), Error> {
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

pub(super) fn probe(target: profiles::Target, json_output: bool, cancel: &AtomicBool) -> Result<u8, Error> {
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

pub(super) fn play(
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
            initial_password: None,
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

pub(super) fn normalize_fingerprint(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

pub(super) fn fingerprint_matches_expected(expected: &str, actual: &str) -> bool {
    let exp = normalize_fingerprint(expected);
    let got = normalize_fingerprint(actual);
    exp.len() == 64 && got.len() == 64 && got == exp
}

pub(super) fn terminal_answer(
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

pub(super) fn stream_options(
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
    devices::normalize_stream_settings(&mut settings);
    devices::validate_settings(&settings)?;
    settings.extras.validate()?;
    Ok((settings, display, privacy, password, password_stdin))
}

pub(super) fn parse_invite_sanitized(raw: &str) -> Result<serde_json::Value, String> {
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

pub(super) fn parse_invite_cmd(options: &[&str], json_output: bool) -> Result<u8, Error> {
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

pub(super) fn validate_persisted_prefs_options(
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

pub(super) fn format_stream_settings_summary(s: &StreamSettings, display_id: Option<&str>) -> String {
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

pub(super) fn prefs_cmd(options: &[&str], json_output: bool, cancel: &AtomicBool) -> Result<(), Error> {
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
