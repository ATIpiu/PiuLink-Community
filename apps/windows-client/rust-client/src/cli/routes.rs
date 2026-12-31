use super::{doctor_bundle::redact_bundle_json, outln, print_json, Error};
use crate::{
    devices::{self, cli as profiles, Endpoint},
    invite, native_session,
};
use serde_json::json;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

const ROUTE_PROBE_TIMEOUT: Duration = Duration::from_millis(1200);

pub(super) fn route_network_priority(network_type: &str) -> u8 {
    match network_type {
        "lan_ipv4" => 0,
        "ipv6" => 1,
        "tailscale" => 2,
        "hostname" => 3,
        "wan_ipv4" => 4,
        "invite" => 5,
        "loopback" => 6,
        "p2p_loopback" => 7,
        _ => 8,
    }
}

#[derive(Clone, Debug)]
pub(super) struct EvaluatedCandidate {
    pub(super) snapshot: devices::routes::RouteCandidateSnapshot,
    pub(super) probed: bool,
    pub(super) reachable: Option<bool>,
    pub(super) latency_ms: Option<u64>,
    pub(super) detail: Option<String>,
}

pub(super) fn select_recommended_route_index(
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
                        let skip_ephemeral_loopback = cand.network_type == "p2p_loopback";
                        let addr = (!skip_ephemeral_loopback)
                            .then_some(cand.address.as_deref())
                            .flatten()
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

pub(super) fn routes_cmd(options: &[&str], json_output: bool, cancel: &AtomicBool) -> Result<(), Error> {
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
