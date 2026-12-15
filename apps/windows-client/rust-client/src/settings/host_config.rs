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
        .join("sunshine.conf"))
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
            "capture" => cfg.capture = value.to_owned(),
            "encoder" => cfg.encoder = value.to_owned(),
            "adapter_name" => cfg.adapter_name = value.to_owned(),
            "output_name" => cfg.output_name = value.to_owned(),
            "hevc_mode" => {
                if matches!(value, "0" | "1" | "2" | "3") {
                    cfg.hevc_mode = value.to_owned();
                }
            }
            "av1_mode" => {
                if matches!(value, "0" | "1" | "2" | "3") {
                    cfg.av1_mode = value.to_owned();
                }
            }
            "nvenc_preset" => {
                if value.parse::<u8>().is_ok_and(|v| (1..=7).contains(&v)) {
                    cfg.nvenc_preset = value.to_owned();
                }
            }
            "nvenc_twopass" => cfg.nvenc_twopass = value.to_owned(),
            "nvenc_split_encode" => cfg.nvenc_split_encode = value.to_owned(),
            "nvenc_realtime_hags" => cfg.nvenc_realtime_hags = parse_conf_bool_strict(value),
            "amd_quality" => cfg.amd_quality = value.to_owned(),
            "amd_usage" => cfg.amd_usage = value.to_owned(),
            "amd_rc" => cfg.amd_rc = value.to_owned(),
            "qsv_preset" => cfg.qsv_preset = value.to_owned(),
            "sw_preset" => cfg.sw_preset = value.to_owned(),
            "stream_audio" => cfg.stream_audio = parse_conf_bool_default_true(value),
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
                    if v >= -1 {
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
    let ping = cfg.ping_timeout.max(-1);
    vec![
        ("capture", opt_str(&cfg.capture)),
        ("encoder", opt_str(&cfg.encoder)),
        ("adapter_name", opt_str(&cfg.adapter_name)),
        ("output_name", opt_str(&cfg.output_name)),
        ("hevc_mode", opt_str(&cfg.hevc_mode)),
        ("av1_mode", opt_str(&cfg.av1_mode)),
        ("nvenc_preset", opt_str(&cfg.nvenc_preset)),
        ("nvenc_twopass", opt_str(&cfg.nvenc_twopass)),
        ("nvenc_split_encode", opt_str(&cfg.nvenc_split_encode)),
        (
            "nvenc_realtime_hags",
            Some(if cfg.nvenc_realtime_hags { "enabled" } else { "disabled" }.to_owned()),
        ),
        ("amd_quality", opt_str(&cfg.amd_quality)),
        ("amd_usage", opt_str(&cfg.amd_usage)),
        ("amd_rc", opt_str(&cfg.amd_rc)),
        ("qsv_preset", opt_str(&cfg.qsv_preset)),
        ("sw_preset", opt_str(&cfg.sw_preset)),
        (
            "stream_audio",
            Some(if cfg.stream_audio { "enabled" } else { "disabled" }.to_owned()),
        ),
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
    std::fs::write(path, merged).map_err(|e| format!("无法写入引擎配置：{e}"))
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
    std::fs::write(&cfg_path, trimmed).map_err(|e| format!("无法保存收件目录配置：{e}"))?;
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

pub(crate) fn upload_diagnostics(preview: &str) -> Result<String, String> {
    logs::upload_preview(preview)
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
