use super::{logs, system, update};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::atomic::AtomicBool;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostEngineConfig {
    // Video / Capture
    pub capture: String,
    pub encoder: String,
    pub adapter_name: String,
    pub output_name: String,
    pub hevc_mode: String,
    pub av1_mode: String,
    // NVENC
    pub nvenc_preset: String,
    pub nvenc_twopass: String,
    pub nvenc_split_encode: String,
    pub nvenc_realtime_hags: bool,
    // AMD AMF / Intel QSV / SW
    pub amd_quality: String,
    pub amd_usage: String,
    pub amd_rc: String,
    pub qsv_preset: String,
    pub sw_preset: String,
    // Audio & Network Engine
    pub stream_audio: bool,
    pub audio_sink: String,
    pub upnp: bool,
    pub fec_percentage: u32,
    pub ping_timeout: i32,
}

impl Default for HostEngineConfig {
    fn default() -> Self {
        Self {
            capture: String::new(),
            encoder: String::new(),
            adapter_name: String::new(),
            output_name: String::new(),
            hevc_mode: String::new(),
            av1_mode: String::new(),
            nvenc_preset: String::new(),
            nvenc_twopass: String::new(),
            nvenc_split_encode: String::new(),
            nvenc_realtime_hags: false,
            amd_quality: String::new(),
            amd_usage: String::new(),
            amd_rc: String::new(),
            qsv_preset: String::new(),
            sw_preset: String::new(),
            stream_audio: true,
            audio_sink: String::new(),
            upnp: false,
            fec_percentage: 20,
            ping_timeout: -1,
        }
    }
}

fn host_engine_config_path() -> Result<PathBuf, String> {
    let local_app_data = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| "未检测到 LOCALAPPDATA 环境变量，无法定位引擎配置文件。".to_owned())?;
    Ok(PathBuf::from(local_app_data)
        .join("PiuLink")
        .join("RustHost")
        .join("host.conf"))
}

fn is_structured_conf_value(value: &str) -> bool {
    value.starts_with('[')
        || value.strip_prefix('{').is_some_and(|body| {
            let body = body.trim_start();
            body.is_empty() || body.starts_with(['"', '}'])
        })
}

fn parse_conf_bool_strict(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "enable" | "enabled" | "on"
    )
}

fn parse_conf_bool_default_true(value: &str) -> bool {
    let trimmed = value.trim();
    matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "true" | "yes" | "enable" | "enabled" | "on"
    ) || trimmed.contains('1')
}

const ALLOWED_CAPTURE: &[&str] = &["wgc", "ddx"];
const ALLOWED_ENCODER: &[&str] = &["nvenc", "amdvce", "quicksync", "software"];
const ALLOWED_CODEC_MODE: &[&str] = &["0", "1", "2", "3"];
const ALLOWED_NVENC_PRESET: &[&str] = &["1", "2", "3", "4", "5", "6", "7"];
const ALLOWED_NVENC_TWOPASS: &[&str] = &["disabled", "quarter_res", "full_res"];
const ALLOWED_NVENC_SPLIT_ENCODE: &[&str] = &["driver_decides", "enabled", "disabled"];
const ALLOWED_AMD_QUALITY: &[&str] = &["balanced", "quality", "speed"];
const ALLOWED_AMD_USAGE: &[&str] = &[
    "ultralowlatency",
    "lowlatency",
    "lowlatency_high_quality",
    "transcoding",
    "webcam",
];
const ALLOWED_AMD_RC: &[&str] = &["vbr_latency", "cbr", "cqp", "vbr_peak"];
const ALLOWED_QSV_PRESET: &[&str] = &[
    "veryslow",
    "slower",
    "slow",
    "medium",
    "fast",
    "faster",
    "veryfast",
];
const ALLOWED_SW_PRESET: &[&str] = &[
    "veryslow",
    "slower",
    "slow",
    "medium",
    "fast",
    "faster",
    "veryfast",
    "ultrafast",
];

fn normalize_allowed_option(value: &str, allowed: &[&str]) -> Option<String> {
    let cleaned = sanitize_conf_scalar(value).to_ascii_lowercase();
    allowed
        .iter()
        .find(|&&candidate| candidate == cleaned)
        .map(|&candidate| candidate.to_owned())
}

fn sanitize_conf_scalar(value: &str) -> String {
    value
        .trim()
        .chars()
        .filter(|&c| !matches!(c, '\r' | '\n' | '\0' | '#'))
        .collect::<String>()
        .trim()
        .to_owned()
}

pub(crate) fn parse_host_engine_config(content: &str) -> HostEngineConfig {
    let mut cfg = HostEngineConfig::default();
    let mut seen = std::collections::HashSet::new();
    let mut lines = content.trim_start_matches('\u{feff}').lines();

    while let Some(line) = lines.next() {
        let Some((raw_key, raw_val)) = line.split_once('=') else {
            continue;
        };
        let key = raw_key.trim();
        if key.is_empty() || key.contains('#') {
            continue;
        }
        let raw_val = raw_val.trim_start();
        if is_structured_conf_value(raw_val) {
            // Skip multiline JSON/array value cleanly so inner lines are never misparsed.
            let mut depth = 0usize;
            let mut quoted = false;
            let mut escaped = false;
            'structured: for part in std::iter::once(raw_val).chain(lines.by_ref()) {
                for c in part.chars() {
                    if !quoted && c == '#' {
                        break;
                    }
                    if quoted {
                        if escaped {
                            escaped = false;
                        } else if c == '\\' {
                            escaped = true;
                        } else if c == '"' {
                            quoted = false;
                        }
                    } else {
                        match c {
                            '"' => quoted = true,
                            '[' | '{' => depth += 1,
                            ']' | '}' => {
                                depth = depth.saturating_sub(1);
                                if depth == 0 {
                                    break 'structured;
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            continue;
        }

        let value = raw_val.split('#').next().unwrap_or("").trim();
        if value.is_empty() || !seen.insert(key.to_owned()) {
            continue;
        }

        match key {
            "capture" => {
                if let Some(v) = normalize_allowed_option(value, ALLOWED_CAPTURE) {
                    cfg.capture = v;
                }
            }
            "encoder" => {
                if let Some(v) = normalize_allowed_option(value, ALLOWED_ENCODER) {
                    cfg.encoder = v;
                }
            }
            "adapter_name" => cfg.adapter_name = value.to_owned(),
            "output_name" => cfg.output_name = value.to_owned(),
            "hevc_mode" => {
                if let Some(v) = normalize_allowed_option(value, ALLOWED_CODEC_MODE) {
                    cfg.hevc_mode = v;
                }
            }
            "av1_mode" => {
                if let Some(v) = normalize_allowed_option(value, ALLOWED_CODEC_MODE) {
                    cfg.av1_mode = v;
                }
            }
            "nvenc_preset" => {
                if let Some(v) = normalize_allowed_option(value, ALLOWED_NVENC_PRESET) {
                    cfg.nvenc_preset = v;
                }
            }
            "nvenc_twopass" => {
                if let Some(v) = normalize_allowed_option(value, ALLOWED_NVENC_TWOPASS) {
                    cfg.nvenc_twopass = v;
                }
            }
            "nvenc_split_encode" => {
                if let Some(v) = normalize_allowed_option(value, ALLOWED_NVENC_SPLIT_ENCODE) {
                    cfg.nvenc_split_encode = v;
                }
            }
            "nvenc_realtime_hags" => cfg.nvenc_realtime_hags = parse_conf_bool_strict(value),
            "amd_quality" => {
                if let Some(v) = normalize_allowed_option(value, ALLOWED_AMD_QUALITY) {
                    cfg.amd_quality = v;
                }
            }
            "amd_usage" => {
                if let Some(v) = normalize_allowed_option(value, ALLOWED_AMD_USAGE) {
                    cfg.amd_usage = v;
                }
            }
            "amd_rc" => {
                if let Some(v) = normalize_allowed_option(value, ALLOWED_AMD_RC) {
                    cfg.amd_rc = v;
                }
            }
            "qsv_preset" => {
                if let Some(v) = normalize_allowed_option(value, ALLOWED_QSV_PRESET) {
                    cfg.qsv_preset = v;
                }
            }
            "sw_preset" => {
                if let Some(v) = normalize_allowed_option(value, ALLOWED_SW_PRESET) {
                    cfg.sw_preset = v;
                }
            }
            "stream_audio" => cfg.stream_audio = parse_conf_bool_default_true(value),
            "audio_sink" => cfg.audio_sink = sanitize_conf_scalar(value),
            "upnp" => cfg.upnp = parse_conf_bool_strict(value),
            "fec_percentage" => {
                if let Ok(v) = value.parse::<u32>() {
                    if (1..=255).contains(&v) {
                        cfg.fec_percentage = v;
                    }
                }
            }
            "ping_timeout" => {
                if let Ok(v) = value.parse::<i32>() {
                    if v == -1 || v >= 1 {
                        cfg.ping_timeout = v;
                    }
                }
            }
            _ => {}
        }
    }

    cfg
}

fn host_engine_managed_entries(cfg: &HostEngineConfig) -> Vec<(&'static str, Option<String>)> {
    let opt_str = |s: &str| {
        let cleaned = sanitize_conf_scalar(s);
        (!cleaned.is_empty()).then_some(cleaned)
    };
    let fec = cfg.fec_percentage.clamp(1, 255);
    let ping = if cfg.ping_timeout <= 0 { -1 } else { cfg.ping_timeout };
    vec![
        ("capture", normalize_allowed_option(&cfg.capture, ALLOWED_CAPTURE)),
        ("encoder", normalize_allowed_option(&cfg.encoder, ALLOWED_ENCODER)),
        ("adapter_name", opt_str(&cfg.adapter_name)),
        ("output_name", opt_str(&cfg.output_name)),
        ("hevc_mode", normalize_allowed_option(&cfg.hevc_mode, ALLOWED_CODEC_MODE)),
        ("av1_mode", normalize_allowed_option(&cfg.av1_mode, ALLOWED_CODEC_MODE)),
        ("nvenc_preset", normalize_allowed_option(&cfg.nvenc_preset, ALLOWED_NVENC_PRESET)),
        ("nvenc_twopass", normalize_allowed_option(&cfg.nvenc_twopass, ALLOWED_NVENC_TWOPASS)),
        ("nvenc_split_encode", normalize_allowed_option(&cfg.nvenc_split_encode, ALLOWED_NVENC_SPLIT_ENCODE)),
        (
            "nvenc_realtime_hags",
            Some(if cfg.nvenc_realtime_hags { "enabled" } else { "disabled" }.to_owned()),
        ),
        ("amd_quality", normalize_allowed_option(&cfg.amd_quality, ALLOWED_AMD_QUALITY)),
        ("amd_usage", normalize_allowed_option(&cfg.amd_usage, ALLOWED_AMD_USAGE)),
        ("amd_rc", normalize_allowed_option(&cfg.amd_rc, ALLOWED_AMD_RC)),
        ("qsv_preset", normalize_allowed_option(&cfg.qsv_preset, ALLOWED_QSV_PRESET)),
        ("sw_preset", normalize_allowed_option(&cfg.sw_preset, ALLOWED_SW_PRESET)),
        (
            "stream_audio",
            Some(if cfg.stream_audio { "enabled" } else { "disabled" }.to_owned()),
        ),
        ("audio_sink", opt_str(&cfg.audio_sink)),
        (
            "upnp",
            Some(if cfg.upnp { "enabled" } else { "disabled" }.to_owned()),
        ),
        ("fec_percentage", Some(fec.to_string())),
        ("ping_timeout", Some(ping.to_string())),
    ]
}

pub(crate) fn merge_host_engine_config(existing: &str, cfg: &HostEngineConfig) -> String {
    let entries = host_engine_managed_entries(cfg);
    let managed_map: std::collections::HashMap<&'static str, Option<String>> =
        entries.iter().cloned().collect();
    let mut emitted = std::collections::HashSet::<&'static str>::new();
    let mut out_lines: Vec<String> = Vec::new();
    let mut lines = existing.trim_start_matches('\u{feff}').lines();

    while let Some(line) = lines.next() {
        let Some((raw_key, raw_val)) = line.split_once('=') else {
            out_lines.push(line.to_owned());
            continue;
        };
        let key = raw_key.trim();
        let raw_val_trimmed = raw_val.trim_start();
        if !key.is_empty() && !key.contains('#') && is_structured_conf_value(raw_val_trimmed) {
            // Preserve unknown structured multiline values verbatim without inspecting inner lines.
            out_lines.push(line.to_owned());
            let mut depth = 0usize;
            let mut quoted = false;
            let mut escaped = false;
            let mut first = true;
            'structured: for part in std::iter::once(raw_val_trimmed).chain(lines.by_ref()) {
                if !first {
                    out_lines.push(part.to_owned());
                }
                first = false;
                for c in part.chars() {
                    if !quoted && c == '#' {
                        break;
                    }
                    if quoted {
                        if escaped {
                            escaped = false;
                        } else if c == '\\' {
                            escaped = true;
                        } else if c == '"' {
                            quoted = false;
                        }
                    } else {
                        match c {
                            '"' => quoted = true,
                            '[' | '{' => depth += 1,
                            ']' | '}' => {
                                depth = depth.saturating_sub(1);
                                if depth == 0 {
                                    break 'structured;
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            continue;
        }

        if let Some((&managed_key, desired)) = managed_map.get_key_value(key) {
            if emitted.insert(managed_key) {
                if let Some(val) = desired {
                    out_lines.push(format!("{managed_key} = {val}"));
                }
            }
            continue;
        }

        out_lines.push(line.to_owned());
    }

    for (key, desired) in entries {
        if !emitted.contains(key) {
            if let Some(val) = desired {
                out_lines.push(format!("{key} = {val}"));
            }
        }
    }

    let mut result = out_lines.join("\n");
    if !result.is_empty() && !result.ends_with('\n') {
        result.push('\n');
    }
    result
}

pub(crate) fn load_host_engine_config_from(path: &Path) -> HostEngineConfig {
    match std::fs::read_to_string(path) {
        Ok(content) => parse_host_engine_config(&content),
        Err(_) => HostEngineConfig::default(),
    }
}

pub(crate) fn save_host_engine_config_to(path: &Path, cfg: &HostEngineConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("无法创建引擎配置目录：{e}"))?;
    }
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let merged = merge_host_engine_config(&existing, cfg);
    crate::devices::write_text_atomic(path, &merged).map_err(|e| format!("无法写入引擎配置：{e}"))
}

pub(crate) fn load_host_engine_config() -> HostEngineConfig {
    match host_engine_config_path() {
        Ok(path) => load_host_engine_config_from(&path),
        Err(_) => HostEngineConfig::default(),
    }
}

pub(crate) fn save_host_engine_config(cfg: &HostEngineConfig) -> Result<(), String> {
    let path = host_engine_config_path()?;
    save_host_engine_config_to(&path, cfg)
}

fn local_file_inbox_config_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|dir| PathBuf::from(dir).join("PiuLink").join("Host").join("file-inbox.txt"))
}

pub(crate) fn load_local_file_inbox() -> String {
    let Some(path) = local_file_inbox_config_path() else {
        return String::new();
    };
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

pub(crate) fn save_local_file_inbox(inbox_path: &str) -> Result<String, String> {
    let trimmed = inbox_path.trim();
    if trimmed.is_empty() {
        return Err("收件目录路径不能为空。".to_owned());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("收件目录路径包含无效控制字符。".to_owned());
    }
    std::fs::create_dir_all(trimmed).map_err(|e| format!("无法创建或访问收件目录：{e}"))?;
    let cfg_path = local_file_inbox_config_path()
        .ok_or_else(|| "未检测到 LOCALAPPDATA，无法保存收件目录配置。".to_owned())?;
    if let Some(parent) = cfg_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("无法创建配置目录：{e}"))?;
    }
    crate::devices::write_text_atomic(&cfg_path, &trimmed).map_err(|e| format!("无法保存收件目录配置：{e}"))?;
    Ok(trimmed.to_owned())
}

pub(crate) fn load_logs() -> Result<String, String> {
    logs::recent()
}

pub(crate) fn clear_logs() -> Result<(), String> {
    logs::clear()
}

pub(crate) fn log_directory() -> Result<PathBuf, String> {
    logs::directory()
}

pub(crate) fn installed_version_label(executable: &Path) -> String {
    if let Some(inst) = system::installation(executable) {
        inst.version
    } else {
        include_str!("../../installer-version.txt").trim().to_owned()
    }
}

pub(crate) fn preview_diagnostics_json(executable: &Path, description: &str) -> Result<String, String> {
    let version = installed_version_label(executable);
    logs::preview_json(&version, description)
}

pub(crate) fn diagnostic_env_summary() -> String {
    logs::device_summary()
}

pub(crate) fn diagnostic_events_json() -> Vec<serde_json::Value> {
    logs::recent_events_json()
}

pub(crate) fn upload_diagnostics(preview: &str, active: Option<&str>) -> Result<String, String> {
    let receipt = logs::upload_preview(preview)?;
    let _ = trigger_local_or_paired_joint_upload(&receipt, active);
    Ok(receipt)
}

pub(crate) fn upload_diagnostics_cli(preview: &str) -> Result<String, String> {
    let receipt = logs::upload_preview(preview)?;
    if let Some(done) = trigger_local_or_paired_joint_upload(&receipt, None) {
        // The GUI owns a long-lived process. The CLI must give the worker
        // time to signal the host before process exit, even on a slow LAN.
        let _ = done.recv_timeout(std::time::Duration::from_secs(10));
    }
    Ok(receipt)
}

fn diagnostic_local_target(addr: &str) -> bool {
    addr.eq_ignore_ascii_case("localhost")
        || addr.split_once(':').is_some_and(|(name, _)| name.eq_ignore_ascii_case("localhost"))
        || addr.parse::<std::net::SocketAddr>().map(|a| a.ip())
            .or_else(|_| addr.parse::<std::net::IpAddr>())
            .is_ok_and(|ip| ip.to_canonical().is_loopback())
}

// Outer None suppresses an unrelated fallback when an active session
// has no eligible pairing. Some(None) permits a local-only installation.
fn joint_target(
    mut paired: Vec<(String, String, Option<String>)>,
    active: Option<&str>,
) -> Option<Option<String>> {
    paired.retain(|(_, address, _)| {
        let address = address.trim();
        crate::devices::routes::is_p2p_loopback_address(address)
            || address.is_empty()
            || (!diagnostic_local_target(address) && !crate::devices::matches_self_host_address(address))
    });
    if let Some(key) = active {
        let mut matches = paired.iter().filter(|(id, addr, _)| id == key || addr == key);
        let id = matches.next()?.0.clone();
        return matches.next().is_none().then_some(Some(id));
    }
    if !paired.is_empty() && paired.iter().all(|p| p.2.is_none()) {
        return None;
    }
    let latest = paired.into_iter().filter(|p| p.2.is_some()).max_by(|a, b| a.2.cmp(&b.2));
    Some(latest.map(|p| p.0))
}

/// Best-effort joint diagnostic upload signal (`POST /v1/diagnostics/upload`) when a paired
/// host is online and reachable via Companion mTLS (port 48011 or discovered companion port).
fn trigger_local_or_paired_joint_upload(
    receipt_id: &str,
    active: Option<&str>,
) -> Option<std::sync::mpsc::Receiver<()>> {
    let corr = receipt_id.trim().to_string();
    if corr.is_empty() {
        return None;
    }
    // Select by profile ID. Cached P2P addresses are never direct upload
    // targets, since a wildcard listener can belong to the local machine.
    let target = joint_target(crate::devices::routes::diagnostic_candidates().ok()?, active)?;
    if target.is_none() && !super::local_host_installed(&std::env::current_exe().ok()?) {
        return None;
    }
    let (notify, done) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("piulink-win-joint-diag".into())
        .spawn(move || {
            let body = serde_json::json!({
                "correlationId": corr,
                "clientPlatform": "windows-client",
                "clientReportId": corr,
                "reason": "user_diagnostic_upload",
            })
            .to_string();
            // Keep the verified route (and its tunnel Arc) alive through the POST.
            let _ = send_joint_signal(target.as_deref(), body.as_bytes());
            let _ = notify.send(());
        })
        .ok()?;
    Some(done)
}

fn send_joint_signal(profile: Option<&str>, body: &[u8]) -> Option<()> {
    use std::sync::{atomic::{AtomicBool, Ordering}, Arc};
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(9);
    let stop = Arc::new(AtomicBool::new(false));
    let cancel = stop.clone();
    let (_guard, finished) = std::sync::mpsc::channel::<()>();
    std::thread::Builder::new().name("piulink-diag-deadline".into()).spawn(move || {
        if matches!(finished.recv_timeout(deadline.saturating_duration_since(Instant::now())),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)) {
            cancel.store(true, Ordering::Release);
        }
    }).ok()?;
    let route;
    let local;
    let (peer, port) = if let Some(id) = profile {
        route = crate::devices::routes::resolve_for_stream(id, &stop).ok()?;
        let paired = route.paired_peer.as_ref()?;
        let port = route.tunnel.as_ref()
            .and_then(crate::invite::Route::forwarded_companion_port)
            .unwrap_or_else(|| paired.companion_port());
        (paired, port)
    } else {
        let address = crate::devices::custom_port()
            .map_or_else(|| "127.0.0.1".to_owned(), |port| format!("127.0.0.1:{port}"));
        local = crate::native_session::PairedHost::discover_cancellable(&address, Some(&stop)).ok()?;
        (&local, local.companion_port())
    };
    if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
        return None;
    }
    let resp = peer.request_until(
        port, "POST", "/v1/diagnostics/upload",
        &[("Content-Type", "application/json; charset=utf-8")],
        body, 4096, deadline,
    ).ok()?;
    (200..300).contains(&resp.status).then_some(())
}

#[derive(Clone, Debug)]
pub(crate) struct UpdateRelease {
    pub version: String,
    pub bytes: u64,
    inner: update::Release,
}

#[derive(Clone)]
pub(crate) struct PreparedUpdate {
    pub path: PathBuf,
    pub downloaded: u64,
    pub reused: u64,
    inner: update::Prepared,
}

impl PreparedUpdate {
    pub(crate) fn open_verified(&self) -> Result<(), String> {
        let _file = self.inner.verified_handle(&AtomicBool::new(false))?;
        system::open(null_mut(), self.path.as_os_str())
    }
}

pub(crate) fn check_for_update(
    executable: &Path,
    cancelled: &AtomicBool,
) -> Result<Option<UpdateRelease>, String> {
    let inst = system::installation(executable).ok_or_else(|| {
        "当前运行为便携版或开发构建，仅 Windows 整合安装版支持在线增量更新。".to_owned()
    })?;
    Ok(update::check(&inst, cancelled)?.map(|inner| UpdateRelease {
        version: inner.version.clone(),
        bytes: inner.bytes,
        inner,
    }))
}

pub(crate) fn prepare_update(
    executable: &Path,
    release: &UpdateRelease,
    cancelled: &AtomicBool,
) -> Result<PreparedUpdate, String> {
    let inst = system::installation(executable).ok_or_else(|| {
        "当前运行为便携版或开发构建，仅 Windows 整合安装版支持在线增量更新。".to_owned()
    })?;
    let prepared = update::prepare(&inst, &release.inner, cancelled)?;
    Ok(PreparedUpdate {
        path: prepared.path.clone(),
        downloaded: prepared.downloaded,
        reused: prepared.reused,
        inner: prepared,
    })
}


pub(crate) fn record_event(code: &str) {
    logs::record(code);
}

pub(crate) fn record_event_detail(code: &str, detail: impl AsRef<str>) {
    logs::record_detail(code, detail.as_ref());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joint_diagnostics_prioritizes_recent_remote_hosts() {
        let paired = vec![
            ("suite".into(), "127.0.0.1:48989".into(), Some("2027-01-04".into())),
            ("inv".into(), "127.254.35.226".into(), Some("2027-01-03".into())),
            ("lan".into(), "pc.example".into(), Some("2027-01-01".into())),
        ];
        assert_eq!(joint_target(paired.clone(), None), Some(Some("inv".into())));
        assert_eq!(joint_target(paired.clone(), Some("lan")), Some(Some("lan".into())));
        assert_eq!(joint_target(paired, Some("unknown")), None);
        assert_eq!(joint_target(Vec::new(), None), Some(None));
        assert!(!diagnostic_local_target("127.0.0.1.example"));
        assert!(trigger_local_or_paired_joint_upload(" ", None).is_none());
    }

    #[test]
    fn localized_enum_values_are_dropped_on_parse_and_merge() {
        let corrupted = "\
capture = 自动 (推荐)
encoder = 自动检测
hevc_mode = 自动
av1_mode = 自动
nvenc_preset = 自动
nvenc_twopass = 自动
nvenc_split_encode = 自动
amd_quality = 自动
amd_usage = 自动
amd_rc = 自动
qsv_preset = 自动
sw_preset = 自动
";
        let parsed = parse_host_engine_config(corrupted);
        assert!(parsed.capture.is_empty());
        assert!(parsed.encoder.is_empty());
        assert!(parsed.hevc_mode.is_empty());
        assert!(parsed.av1_mode.is_empty());
        assert!(parsed.nvenc_preset.is_empty());
        assert!(parsed.nvenc_twopass.is_empty());
        assert!(parsed.nvenc_split_encode.is_empty());
        assert!(parsed.amd_quality.is_empty());
        assert!(parsed.amd_usage.is_empty());
        assert!(parsed.amd_rc.is_empty());
        assert!(parsed.qsv_preset.is_empty());
        assert!(parsed.sw_preset.is_empty());

        let mut cfg = HostEngineConfig::default();
        cfg.capture = "自动 (推荐)".to_owned();
        cfg.encoder = "NVENC".to_owned();
        cfg.nvenc_twopass = "自动".to_owned();
        cfg.amd_rc = "cbr".to_owned();
        let merged = merge_host_engine_config(corrupted, &cfg);
        assert!(!merged.contains("capture ="));
        assert!(merged.contains("encoder = nvenc"));
        assert!(!merged.contains("nvenc_twopass ="));
        assert!(merged.contains("amd_rc = cbr"));
    }
}
