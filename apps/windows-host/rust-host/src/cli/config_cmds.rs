use super::{emit_usage_error, take_bool_flag, Result};
use anyhow::bail;
use piulink_host_core::access_authority::DeviceAccessAuthority;
use piulink_host_core::config::HostConfig;
use piulink_host_core::local_access::{LocalAccessClient, WireRequest, WireState};
use std::time::Duration;

pub(super) fn canonical_pref_key(raw: &str) -> Option<&'static str> {
    let normalized: String = raw
        .trim()
        .chars()
        .filter(|c| *c != '-' && *c != '_')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match normalized.as_str() {
        "autostart" => Some("autoStart"),
        "silentstart" => Some("silentStart"),
        "recoverwindows" => Some("recoverWindows"),
        "sessionguardian" => Some("sessionGuardian"),
        "autounlockenabled" | "autounlock" | "autounlockagent" => Some("autoUnlockEnabled"),
        "exclusivedisplay" => Some("exclusiveDisplay"),
        "smartdisplay" => Some("smartDisplay"),
        "staticlowhz" => Some("staticLowHz"),
        "public" | "publicenabled" => Some("public"),
        _ => None,
    }
}

pub(super) fn parse_bool_toggle(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" | "enable" | "enabled" => Some(true),
        "off" | "false" | "0" | "no" | "disable" | "disabled" => Some(false),
        _ => None,
    }
}

pub(super) fn prefs_json_from_wire_state(st: &WireState) -> serde_json::Value {
    serde_json::json!({
        "autoStart": st.auto_start,
        "silentStart": st.silent_start,
        "recoverWindows": st.recover_windows,
        "sessionGuardian": st.session_guardian,
        "autoUnlockEnabled": st.auto_unlock_enabled,
        "exclusiveDisplay": st.exclusive_display,
        "smartDisplay": st.smart_display,
        "staticLowHz": st.static_low_hz,
        "public": st.public_enabled,
    })
}

pub(super) fn prefs_json_from_config(p: &piulink_host_core::config::HostPreferences) -> serde_json::Value {
    serde_json::json!({
        "autoStart": p.auto_start,
        "silentStart": p.silent_start,
        "recoverWindows": p.recover_windows,
        "sessionGuardian": p.session_guardian,
        "autoUnlockEnabled": p.auto_unlock_enabled,
        "exclusiveDisplay": p.exclusive_display,
        "smartDisplay": p.smart_display,
        "staticLowHz": p.static_low_hz,
        "public": p.public_enabled,
    })
}

pub(super) fn redact_invite_link(link: &str) -> String {
    match link.split_once('#') {
        Some((prefix, _)) => format!("{prefix}#<redacted>"),
        None => "<redacted>".to_string(),
    }
}

pub(super) fn format_invite_link_for_output(
    link: Option<&str>,
    reveal: bool,
) -> (Option<String>, bool) {
    let shown = link.map(|l| {
        if reveal {
            l.to_string()
        } else {
            redact_invite_link(l)
        }
    });
    (shown, link.is_some() && !reveal)
}

pub(super) fn build_invite_mutation_json(
    action: &str,
    enabled: bool,
    invitation_presentations: u64,
    link: Option<&str>,
    reveal: bool,
) -> serde_json::Value {
    let (shown_link, link_redacted) = format_invite_link_for_output(link, reveal);
    serde_json::json!({
        "ok": true,
        "action": action,
        "enabled": enabled,
        "invitationPresentations": invitation_presentations,
        "linkRedacted": link_redacted,
        "link": shown_link,
    })
}

pub(super) fn format_invite_mutation_text(
    action: &str,
    enabled: bool,
    link: Option<&str>,
    reveal: bool,
) -> String {
    if action == "disable" {
        "Invite disabled.".to_string()
    } else if let Some(link) = link {
        if reveal {
            link.to_string()
        } else {
            format!(
                "{} (redacted; pass --reveal to show full link)",
                redact_invite_link(link)
            )
        }
    } else {
        format!("Invite enabled: {enabled}")
    }
}


pub(super) fn cmd_prefs(args: &mut Vec<String>, as_json: bool, pipe_name: &str, config: &HostConfig) -> Result<u8> {
    let sub = args
        .get(1)
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "show".to_string());
        match sub.as_str() {
        "show" => {
            if args.len() > 2 {
                return emit_usage_error(
                    "Usage: piulink-host prefs [show|set <key> <on|off>] [--json]",
                    as_json,
                );
            }
            #[cfg(windows)]
            let pipe_state = LocalAccessClient::send(
                &pipe_name,
                &WireRequest::simple("status"),
                1500,
            )
            .ok()
            .and_then(|r| r.state);
            #[cfg(not(windows))]
            let pipe_state: Option<WireState> = None;

            let (via, prefs_val) = match pipe_state {
                Some(ref st) => ("localAccess", prefs_json_from_wire_state(st)),
                None => ("config", prefs_json_from_config(&config.load_preferences())),
            };
            if as_json {
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "via": via,
                        "preferences": prefs_val,
                    }))?
                );
            } else {
                cli_println!("Host preferences ({via}):");
                if let Some(obj) = prefs_val.as_object() {
                    for (k, v) in obj {
                        cli_println!("  {k:<18} = {}", if v.as_bool() == Some(true) { "on" } else { "off" });
                    }
                }
            }
            Ok(0)
        }
        "set" => {
            if args.len() != 4 {
                return emit_usage_error(
                    "Usage: piulink-host prefs set <autoStart|silentStart|recoverWindows|sessionGuardian|autoUnlockEnabled|exclusiveDisplay|smartDisplay|staticLowHz|public> <on|off> [--json]",
                    as_json,
                );
            }
            let Some(key) = canonical_pref_key(&args[2]) else {
                return emit_usage_error(
                    &format!(
                        "Unknown preference '{}'. Expected one of: autoStart, silentStart, recoverWindows, sessionGuardian, autoUnlockEnabled, exclusiveDisplay, smartDisplay, staticLowHz, public.",
                        args[2]
                    ),
                    as_json,
                );
            };
            let Some(val) = parse_bool_toggle(&args[3]) else {
                return emit_usage_error(
                    &format!("Invalid boolean value '{}': expected on|off (or true|false).", args[3]),
                    as_json,
                );
            };

            #[cfg(windows)]
            {
                let req = if key == "public" {
                    let mut r = WireRequest::simple("setPublic");
                    r.public_enabled = Some(val);
                    r
                } else {
                    let mut r = WireRequest::simple("setHostPref");
                    r.pref_name = Some(key.to_string());
                    r.pref_value = Some(val);
                    r
                };
                if let Ok(reply) = LocalAccessClient::send(&pipe_name, &req, 3000) {
                    if let Some(err) = reply.error {
                        bail!("{err}");
                    }
                    let Some(st) = reply.state else {
                        bail!("Host returned empty state.");
                    };
                    let prefs_val = prefs_json_from_wire_state(&st);
                    if as_json {
                        cli_println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "ok": true,
                                "via": "localAccess",
                                "key": key,
                                "value": val,
                                "preferences": prefs_val,
                            }))?
                        );
                    } else {
                        cli_println!("Updated {key} = {} (via localAccess).", if val { "on" } else { "off" });
                    }
                    return Ok(0);
                }
            }

            // Offline config fallback when LocalAccess daemon is not running
            if key == "public" && val {
                let auth = DeviceAccessAuthority::open(config.root_dir.join("device-access.json"))?;
                if !auth.has_password() {
                    bail!("Host password is required for this operation.");
                }
            }
            let mut prefs = config.load_preferences();
            match key {
                "autoStart" => prefs.auto_start = val,
                "silentStart" => prefs.silent_start = val,
                "recoverWindows" => prefs.recover_windows = val,
                "sessionGuardian" => prefs.session_guardian = val,
                "autoUnlockEnabled" => prefs.auto_unlock_enabled = val,
                "exclusiveDisplay" => prefs.exclusive_display = val,
                "smartDisplay" => prefs.smart_display = val,
                "staticLowHz" => prefs.static_low_hz = val,
                "public" => prefs.public_enabled = val,
                _ => unreachable!(),
            }
            config.save_preferences(&prefs)?;
            let prefs_val = prefs_json_from_config(&prefs);
            if as_json {
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "ok": true,
                        "via": "config",
                        "key": key,
                        "value": val,
                        "preferences": prefs_val,
                    }))?
                );
            } else {
                cli_println!("Updated {key} = {} (saved to config).", if val { "on" } else { "off" });
            }
            Ok(0)
        }
        _ => emit_usage_error(
            &format!("Invalid prefs action '{sub}'. Expected show|set."),
            as_json,
        ),
    }
}

pub(super) fn cmd_invite(args: &mut Vec<String>, as_json: bool, pipe_name: &str, config: &HostConfig) -> Result<u8> {
    let reveal = take_bool_flag(args, "--reveal");
    let sub = args
        .get(1)
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "status".to_string());
    if args.len() > 2 {
        return emit_usage_error(
            "Usage: piulink-host invite <status|enable|rotate|disable> [--reveal] [--json]",
            as_json,
        );
    }
        match sub.as_str() {
        "status" => {
            #[cfg(windows)]
            let pipe_reply = LocalAccessClient::send(
                &pipe_name,
                &WireRequest::simple("status"),
                2000,
            )
            .ok();
            #[cfg(not(windows))]
            let pipe_reply: Option<piulink_host_core::local_access::WireReply> = None;

            if let Some(st) = pipe_reply.and_then(|r| r.state) {
                let shown_link = st.link.as_deref().map(|l| {
                    if reveal {
                        l.to_string()
                    } else {
                        redact_invite_link(l)
                    }
                });
                if as_json {
                    cli_println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "via": "localAccess",
                            "enabled": st.enabled,
                            "hasPassword": st.has_password,
                            "invitationPresentations": st.invitation_presentations,
                            "linkRedacted": st.link.is_some() && !reveal,
                            "link": shown_link,
                        }))?
                    );
                } else if st.enabled {
                    cli_println!(
                        "Invite enabled: true (presentations: {}, link: {})",
                        st.invitation_presentations,
                        shown_link.as_deref().unwrap_or("<none>")
                    );
                } else {
                    cli_println!("Invite enabled: false");
                }
                return Ok(0);
            }

            let auth =
                DeviceAccessAuthority::open(config.root_dir.join("device-access.json"))?;
            let raw_link = auth.invite_link();
            let shown_link = raw_link.map(|l| {
                if reveal {
                    l.to_string()
                } else {
                    redact_invite_link(l)
                }
            });
            if as_json {
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "via": "offline",
                        "enabled": auth.invite_enabled(),
                        "hasPassword": auth.has_password(),
                        "linkRedacted": raw_link.is_some() && !reveal,
                        "link": shown_link,
                    }))?
                );
            } else if auth.invite_enabled() {
                cli_println!(
                    "Invite enabled: true (offline, link: {})",
                    shown_link.as_deref().unwrap_or("<none>")
                );
            } else {
                cli_println!("Invite enabled: false (offline)");
            }
            Ok(0)
        }
        "enable" | "rotate" | "disable" => {
            #[cfg(windows)]
            {
                let wire_cmd = match sub.as_str() {
                    "enable" => "enableInvite",
                    "rotate" => "rotateInvite",
                    "disable" => "disableInvite",
                    _ => unreachable!(),
                };
                let reply = LocalAccessClient::send(
                    &pipe_name,
                    &WireRequest::simple(wire_cmd),
                    5000,
                )?;
                if let Some(err) = reply.error {
                    bail!("{err}");
                }
                let Some(st) = reply.state else {
                    bail!("Host returned empty state.");
                };
                if as_json {
                    cli_println!(
                        "{}",
                        serde_json::to_string_pretty(&build_invite_mutation_json(
                            &sub,
                            st.enabled,
                            st.invitation_presentations,
                            st.link.as_deref(),
                            reveal,
                        ))?
                    );
                } else {
                    cli_println!(
                        "{}",
                        format_invite_mutation_text(&sub, st.enabled, st.link.as_deref(), reveal)
                    );
                }
                Ok(0)
            }
            #[cfg(not(windows))]
            {
                bail!("invite mutations require Windows named pipes.");
            }
        }
        _ => emit_usage_error(
            &format!("Invalid invite subcommand '{sub}'. Expected status|enable|rotate|disable."),
            as_json,
        ),
    }
}

pub(super) fn cmd_devices(args: &[String], as_json: bool, pipe_name: &str, config: &HostConfig) -> Result<u8> {
    let sub = args
        .get(1)
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "list".to_string());
        match sub.as_str() {
        "list" => {
            if args.len() > 2 {
                return emit_usage_error(
                    "Usage: piulink-host devices [list|revoke <fp>|remove <fp>] [--json]",
                    as_json,
                );
            }
            #[cfg(windows)]
            let pipe_reply = LocalAccessClient::send(
                &pipe_name,
                &WireRequest::simple("devices"),
                2500,
            )
            .ok();
            #[cfg(not(windows))]
            let pipe_reply: Option<piulink_host_core::local_access::WireReply> = None;

            let (via, devices) = if let Some(devs) =
                pipe_reply.and_then(|r| r.state).and_then(|s| s.devices)
            {
                ("localAccess", devs)
            } else {
                let auth = DeviceAccessAuthority::open(
                    config.root_dir.join("device-access.json"),
                )?;
                ("offline", auth.devices().to_vec())
            };

            if as_json {
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "via": via,
                        "count": devices.len(),
                        "devices": devices,
                    }))?
                );
            } else if devices.is_empty() {
                cli_println!("No paired devices ({via}).");
            } else {
                for d in &devices {
                    cli_println!("{}  trusted={}  fp={}", d.name, d.trusted, d.fingerprint);
                }
            }
            Ok(0)
        }
        "revoke" | "remove" => {
            if args.len() != 3 || args[2].trim().is_empty() {
                return emit_usage_error(
                    &format!("Usage: piulink-host devices {sub} <fingerprint> [--json]"),
                    as_json,
                );
            }
            #[cfg(windows)]
            {
                let fp = args[2].trim().to_string();
                let wire_cmd = if sub == "revoke" {
                    "revokeDeviceTrust"
                } else {
                    "removeDevice"
                };
                let mut req = WireRequest::simple(wire_cmd);
                req.device_fingerprint = Some(fp.clone());
                let reply = LocalAccessClient::send(&pipe_name, &req, 5000)?;
                if let Some(err) = reply.error {
                    bail!("{err}");
                }
                let Some(st) = reply.state else {
                    bail!("Host returned empty state.");
                };
                if as_json {
                    cli_println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "ok": true,
                            "action": sub,
                            "fingerprint": fp,
                            "deviceOutcome": st.device_outcome,
                            "devices": st.devices,
                        }))?
                    );
                } else {
                    cli_println!("Device {fp} action '{sub}' completed ({:?}).", st.device_outcome);
                }
                Ok(0)
            }
            #[cfg(not(windows))]
            {
                bail!("devices mutations require Windows named pipes.");
            }
        }
        _ => emit_usage_error(
            &format!("Invalid devices subcommand '{sub}'. Expected list|revoke|remove."),
            as_json,
        ),
    }
}

pub(super) fn cmd_approvals(args: &[String], as_json: bool, pipe_name: &str, config: &HostConfig) -> Result<u8> {
    let sub = args
        .get(1)
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "status".to_string());
        match sub.as_str() {
        "status" | "pending" => {
            if args.len() > 2 {
                return emit_usage_error(
                    "Usage: piulink-host approvals [status|approve <id>|reject <id>] [--json]",
                    as_json,
                );
            }
            #[cfg(windows)]
            let pipe_reply = LocalAccessClient::send(
                &pipe_name,
                &WireRequest::simple("status"),
                2500,
            )
            .ok();
            #[cfg(not(windows))]
            let pipe_reply: Option<piulink_host_core::local_access::WireReply> = None;

            let (via, pending) = if let Some(st) = pipe_reply.and_then(|r| r.state) {
                ("localAccess", st.approval)
            } else {
                let auth = DeviceAccessAuthority::open(
                    config.root_dir.join("device-access.json"),
                )?;
                ("offline", auth.pending_approval())
            };

            if as_json {
                cli_println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "via": via,
                        "hasPending": pending.is_some(),
                        "pending": pending,
                    }))?
                );
            } else if let Some(p) = &pending {
                cli_println!(
                    "Pending approval ({via}): id={} label=\"{}\"",
                    p.id, p.label
                );
            } else {
                cli_println!("No pending approval requests ({via}).");
            }
            Ok(0)
        }
        "approve" | "allow" | "reject" | "deny" => {
            if args.len() != 3 || args[2].trim().is_empty() {
                return emit_usage_error(
                    "Usage: piulink-host approvals <approve|reject> <approval_id> [--json]",
                    as_json,
                );
            }
            #[cfg(windows)]
            {
                let id = args[2].trim().to_string();
                let is_approve = matches!(sub.as_str(), "approve" | "allow");
                let wire_cmd = if is_approve { "approve" } else { "rejectApproval" };
                let mut req = WireRequest::simple(wire_cmd);
                req.approval = Some(id.clone());
                let reply = LocalAccessClient::send(&pipe_name, &req, 5000)?;
                if let Some(err) = reply.error {
                    bail!("{err}");
                }
                let Some(st) = reply.state else {
                    bail!("Host returned empty state.");
                };
                let action_label = if is_approve { "approve" } else { "reject" };
                if as_json {
                    cli_println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "ok": true,
                            "action": action_label,
                            "id": id,
                            "pending": st.approval,
                        }))?
                    );
                } else {
                    cli_println!("Approval {id}: {action_label} succeeded.");
                }
                Ok(0)
            }
            #[cfg(not(windows))]
            {
                bail!("approvals mutations require Windows named pipes.");
            }
        }
        _ => emit_usage_error(
            &format!("Invalid approvals subcommand '{sub}'. Expected status|approve|reject."),
            as_json,
        ),
    }
}
