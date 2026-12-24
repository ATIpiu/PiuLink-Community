//! PipeWire / PulseAudio (`pactl` / `wpctl` / `pacat`) virtual microphone
//! sink/source routing planner, lease tracker, and state persistence.

use crate::host_state::{now_epoch_secs, write_atomic_private};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const DEFAULT_MIC_SINK: &str = "piulink_remote_mic_sink";
pub const DEFAULT_MIC_SOURCE: &str = "piulink_remote_mic_source";
pub const DEFAULT_MIC_DESCRIPTION: &str = "PiuLink_Remote_Microphone";
pub const MIC_PCM_RATE: u32 = 16_000;
pub const MIC_PCM_CHANNELS: u8 = 1;
pub const MIC_PCM_FRAME_BYTES: usize = 640; // 20 ms @ 16 kHz mono s16le

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioBackend {
    PipeWire,
    PulseAudio,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioCommand {
    pub program: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MicrophoneStatus {
    pub supported: bool,
    pub in_use: bool,
    pub sink: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MicrophoneStateData {
    pub backend: AudioBackend,
    pub sink_name: String,
    pub source_name: String,
    #[serde(default)]
    pub leases: BTreeMap<String, String>,
    pub updated_at_epoch_secs: u64,
}

/// Validates a PulseAudio / PipeWire sink or source name (`[A-Za-z0-9._:-]+`, no leading `-`).
pub fn is_valid_audio_device_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

impl Default for MicrophoneStateData {
    fn default() -> Self {
        let sink_name = std::env::var("PIULINK_MICROPHONE_SINK")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| is_valid_audio_device_name(s))
            .unwrap_or_else(|| DEFAULT_MIC_SINK.to_string());
        let source_name = std::env::var("PIULINK_MICROPHONE_SOURCE")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| is_valid_audio_device_name(s))
            .unwrap_or_else(|| DEFAULT_MIC_SOURCE.to_string());
        Self {
            backend: AudioBackend::PipeWire,
            sink_name,
            source_name,
            leases: BTreeMap::new(),
            updated_at_epoch_secs: now_epoch_secs(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MicrophoneManager {
    path: PathBuf,
    state: MicrophoneStateData,
}

impl MicrophoneManager {
    pub fn open(path: PathBuf) -> Result<Self> {
        let state: MicrophoneStateData = if path.exists() {
            match fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<MicrophoneStateData>(&raw).ok())
            {
                Some(parsed)
                    if is_valid_audio_device_name(&parsed.sink_name)
                        && is_valid_audio_device_name(&parsed.source_name) =>
                {
                    parsed
                }
                _ => {
                    eprintln!(
                        "Ignoring corrupted microphone state JSON at {}; recovering defaults.",
                        path.display()
                    );
                    MicrophoneStateData::default()
                }
            }
        } else {
            MicrophoneStateData::default()
        };
        Ok(Self { path, state })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn state(&self) -> &MicrophoneStateData {
        &self.state
    }

    pub fn set_devices(&mut self, sink: impl Into<String>, source: impl Into<String>) -> Result<()> {
        let sink = sink.into();
        let source = source.into();
        if !is_valid_audio_device_name(&sink) {
            bail!("Invalid microphone sink name: {sink}");
        }
        if !is_valid_audio_device_name(&source) {
            bail!("Invalid microphone source name: {source}");
        }
        self.state.sink_name = sink;
        self.state.source_name = source;
        self.save()
    }

    pub fn select_lease(&mut self, owner_fingerprint: &str, lease_id: &str) -> Result<()> {
        self.state
            .leases
            .insert(owner_fingerprint.to_string(), lease_id.to_string());
        self.save()
    }

    pub fn release_lease(&mut self, owner_fingerprint: &str, lease_id: &str) -> Result<bool> {
        let matches = self
            .state
            .leases
            .get(owner_fingerprint)
            .is_some_and(|current| current == lease_id);
        if matches {
            self.state.leases.remove(owner_fingerprint);
            self.save()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn owns_lease(&self, owner_fingerprint: &str, lease_id: &str) -> bool {
        self.state
            .leases
            .get(owner_fingerprint)
            .is_some_and(|current| current == lease_id)
    }

    pub fn revoke_leases(&mut self, owner_filter: Option<&str>) -> Result<usize> {
        let before = self.state.leases.len();
        match owner_filter.map(str::trim).filter(|s| !s.is_empty()) {
            Some(target) => {
                self.state
                    .leases
                    .retain(|owner, _| !owner.eq_ignore_ascii_case(target));
            }
            None => {
                self.state.leases.clear();
            }
        }
        let removed = before.saturating_sub(self.state.leases.len());
        if removed > 0 {
            self.save()?;
        }
        Ok(removed)
    }

    pub fn save(&self) -> Result<()> {
        let mut snap = self.state.clone();
        snap.updated_at_epoch_secs = now_epoch_secs();
        let bytes = serde_json::to_vec_pretty(&snap).context("serialize microphone state")?;
        write_atomic_private(&self.path, &bytes)
    }

    /// Plans `pactl` / `wpctl` setup commands to create and route the virtual microphone.
    pub fn plan_setup_commands(&self) -> Vec<AudioCommand> {
        let mut cmds = vec![
            AudioCommand {
                program: "pactl".to_string(),
                args: vec![
                    "load-module".to_string(),
                    "module-null-sink".to_string(),
                    format!("sink_name={}", self.state.sink_name),
                    "sink_properties=device.description=PiuLink_Remote_Microphone_Sink".to_string(),
                    format!("rate={MIC_PCM_RATE}"),
                    format!("channels={MIC_PCM_CHANNELS}"),
                ],
            },
            AudioCommand {
                program: "pactl".to_string(),
                args: vec![
                    "load-module".to_string(),
                    "module-remap-source".to_string(),
                    format!("master={}.monitor", self.state.sink_name),
                    format!("source_name={}", self.state.source_name),
                    format!("source_properties=device.description={DEFAULT_MIC_DESCRIPTION}"),
                ],
            },
        ];

        if self.state.backend == AudioBackend::PipeWire {
            cmds.push(AudioCommand {
                program: "wpctl".to_string(),
                args: vec!["status".to_string()],
            });
        }
        cmds
    }

    /// Plans the `pacat` raw PCM playback command feeding the virtual microphone sink.
    pub fn plan_pacat_command(&self) -> AudioCommand {
        AudioCommand {
            program: "pacat".to_string(),
            args: vec![
                "--playback".to_string(),
                "--raw".to_string(),
                format!("--device={}", self.state.sink_name),
                format!("--rate={MIC_PCM_RATE}"),
                format!("--channels={MIC_PCM_CHANNELS}"),
                "--format=s16le".to_string(),
                "--latency-msec=40".to_string(),
            ],
        }
    }

    /// Evaluates `pactl list short sources` output for this manager's virtual source.
    pub fn status_from_pactl(&self, pactl_sources_output: &str) -> MicrophoneStatus {
        let (supported, in_use) = parse_pactl_short_sources(pactl_sources_output, &self.state.source_name);
        MicrophoneStatus {
            supported,
            in_use,
            sink: self.state.sink_name.clone(),
            source: self.state.source_name.clone(),
        }
    }

    /// Queries the live PulseAudio / PipeWire server via `pactl list short sources`
    /// with a bounded 2-second timeout, returning an actionable error when `pactl` is
    /// missing or the audio daemon is unreachable.
    pub fn probe_live_status(&self) -> Result<MicrophoneStatus> {
        let (status, out, err_out) = run_pactl_with_timeout(
            &["list", "short", "sources"],
            std::time::Duration::from_secs(2),
            "list short sources",
        )?;
        if status.success() {
            return Ok(self.status_from_pactl(&out));
        }
        Err(classify_pactl_failure(
            "list short sources",
            status.code(),
            &err_out,
        ))
    }

    /// Queries the live PulseAudio / PipeWire server via `pactl list short sources`
    /// with a bounded 2-second timeout.
    pub fn query_live_status(&self) -> MicrophoneStatus {
        self.probe_live_status().unwrap_or_else(|_| MicrophoneStatus {
            supported: false,
            in_use: false,
            sink: self.state.sink_name.clone(),
            source: self.state.source_name.clone(),
        })
    }
}

/// Parses `pactl list short sources` output and returns `(supported, in_use)`.
/// Mirrors `LinuxMicrophone.cs`: tab-delimited fields where `fields[1] == source`
/// and the last field is `"RUNNING"` when actively captured.
pub fn parse_pactl_short_sources(output: &str, target_source: &str) -> (bool, bool) {
    for line in output.lines() {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            continue;
        }
        let fields: Vec<&str> = trimmed.split('\t').collect();
        if fields.len() >= 5 && fields[1] == target_source {
            let state = fields[fields.len() - 1];
            return (true, state == "RUNNING");
        }
    }
    (false, false)
}

/// Returns `true` if `device_name` is a PiuLink-owned virtual sink/source that must never
/// be persisted as the user's pre-session default audio device.
pub fn is_piulink_virtual_audio_device(device_name: &str) -> bool {
    let name = device_name.trim();
    name == "piulink_desktop"
        || name == "piulink_desktop.monitor"
        || name == DEFAULT_MIC_SINK
        || name == DEFAULT_MIC_SOURCE
        || name.starts_with("piulink_mic_")
        || name.starts_with("piulink_mic_source_")
        || name.starts_with(&format!("{DEFAULT_MIC_SINK}."))
}

/// Parses `pactl list short modules` output and returns module IDs belonging to
/// orphaned PiuLink virtual audio sinks/sources left behind by an unclean crash.
pub fn parse_orphaned_audio_modules(pactl_modules_output: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for line in pactl_modules_output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut fields = trimmed.split('\t');
        let Some(id) = fields.next().map(str::trim).filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())) else {
            continue;
        };
        let _module_name = fields.next();
        let args = fields.collect::<Vec<_>>().join(" ");
        let is_piulink = args.contains("sink_name=piulink_desktop")
            || args.contains("sink_name=piulink_mic_")
            || args.contains("source_name=piulink_mic_source_")
            || args.contains(&format!("sink_name={DEFAULT_MIC_SINK}"))
            || args.contains(&format!("source_name={DEFAULT_MIC_SOURCE}"));
        if is_piulink {
            ids.push(id.to_string());
        }
    }
    ids
}

/// Plans `pactl unload-module <id>` commands to sweep orphaned PiuLink audio modules.
pub fn plan_sweep_orphaned_modules(pactl_modules_output: &str) -> Vec<AudioCommand> {
    parse_orphaned_audio_modules(pactl_modules_output)
        .into_iter()
        .map(|id| AudioCommand {
            program: "pactl".to_string(),
            args: vec!["unload-module".to_string(), id],
        })
        .collect()
}

/// Process-wide RAII guard ensuring only one active Linux remote microphone stream at a time.
pub struct LinuxMicrophoneSlotGuard;

static LINUX_MIC_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

impl LinuxMicrophoneSlotGuard {
    pub fn try_acquire() -> Option<Self> {
        use std::sync::atomic::Ordering;
        if LINUX_MIC_ACTIVE
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            Some(Self)
        } else {
            None
        }
    }
}

impl Drop for LinuxMicrophoneSlotGuard {
    fn drop(&mut self) {
        LINUX_MIC_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Live `pacat` playback bridge that feeds incoming 16 kHz mono s16le PCM frames into the
/// PulseAudio / PipeWire virtual microphone sink.
pub struct LinuxMicrophoneOutput {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    device_name: String,
    loaded_module_ids: Vec<String>,
}

fn classify_audio_tool_spawn_error(tool: &str, err: &std::io::Error) -> anyhow::Error {
    if err.kind() == std::io::ErrorKind::NotFound {
        anyhow::anyhow!(
            "Required audio utility '{tool}' was not found in PATH. Install the 'pulseaudio-utils' package (provides pactl and pacat) to enable Linux virtual microphone support."
        )
    } else {
        anyhow::anyhow!("Failed to execute '{tool}': {err}")
    }
}

fn is_daemon_unreachable_stderr(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("connection failure")
        || lower.contains("connection refused")
        || lower.contains("pa_context_connect")
        || lower.contains("connection terminated")
        || lower.contains("failed to connect")
        || lower.contains("no pulseaudio")
        || lower.contains("server not found")
}

fn classify_pactl_failure(action: &str, code: Option<i32>, stderr: &str) -> anyhow::Error {
    let trimmed = stderr.trim();
    let detail = if trimmed.is_empty() {
        String::new()
    } else {
        format!(": {trimmed}")
    };
    if is_daemon_unreachable_stderr(trimmed) {
        anyhow::anyhow!(
            "PulseAudio/PipeWire daemon is unreachable while running 'pactl {action}'{detail}. Ensure pipewire-pulse or pulseaudio is running in the user session."
        )
    } else {
        let code_str = code
            .map(|c| format!(" (exit code {c})"))
            .unwrap_or_default();
        anyhow::anyhow!("'pactl {action}' failed{code_str}{detail}.")
    }
}

fn spawn_and_verify_pacat(
    program: &str,
    args: &[String],
    settle: std::time::Duration,
) -> Result<(std::process::Child, std::process::ChildStdin)> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| classify_audio_tool_spawn_error(program, &e))?;

    let settle_deadline = Instant::now() + settle;
    let exited_status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                let remaining = settle_deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break None;
                }
                std::thread::sleep(remaining.min(Duration::from_millis(10)));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("Failed to verify '{program}' startup status: {e}");
            }
        }
    };

    if let Some(status) = exited_status {
        let mut err_buf = String::new();
        if let Some(stderr) = child.stderr.take() {
            let _ = std::io::Read::take(stderr, 64 * 1024).read_to_string(&mut err_buf);
        }
        let trimmed = err_buf.trim();
        let detail = if trimmed.is_empty() {
            String::new()
        } else {
            format!(": {trimmed}")
        };
        bail!("'{program}' exited immediately after launch ({status}){detail}.");
    }
    // Drain stderr in the background so a long-lived pacat process never blocks on a full pipe.
    if let Some(stderr) = child.stderr.take() {
        let mut stderr = stderr;
        let _ = std::thread::Builder::new()
            .name("piulink-pacat-stderr".to_string())
            .spawn(move || {
                let _ = std::io::copy(&mut stderr, &mut std::io::sink());
            });
    }

    let stdin = child
        .stdin
        .take()
        .context("pacat process did not provide stdin pipe")?;
    Ok((child, stdin))
}

fn parse_loaded_module_id(stdout: &str) -> Option<String> {
    let trimmed = stdout.trim();
    if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn unload_modules_reverse(module_ids: &[String]) {
    for id in module_ids.iter().rev() {
        let action = format!("unload-module {id}");
        let _ = run_pactl_with_timeout(
            &["unload-module", id.as_str()],
            std::time::Duration::from_secs(2),
            &action,
        );
    }
}

/// Best-effort sweep of orphaned PiuLink virtual audio modules left behind by an unclean exit.
pub fn sweep_orphaned_audio_modules() -> usize {
    let Ok((status, out, _err)) = run_pactl_with_timeout(
        &["list", "short", "modules"],
        std::time::Duration::from_secs(2),
        "list short modules",
    ) else {
        return 0;
    };
    if !status.success() {
        return 0;
    }
    let cmds = plan_sweep_orphaned_modules(&out);
    let mut unloaded = 0usize;
    for cmd in cmds {
        if cmd.program == "pactl" && cmd.args.len() == 2 {
            let arg_refs: Vec<&str> = cmd.args.iter().map(String::as_str).collect();
            let action = cmd.args.join(" ");
            if let Ok((st, _, _)) = run_pactl_with_timeout(
                &arg_refs,
                std::time::Duration::from_secs(2),
                &action,
            ) {
                if st.success() {
                    unloaded += 1;
                }
            }
        }
    }
    unloaded
}

fn pactl_runtime_env_overrides() -> Vec<(&'static str, String)> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut envs = vec![("LC_ALL", "C".to_string())];
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        #[cfg(unix)]
        {
            let uid = unsafe { libc::geteuid() };
            let candidate = format!("/run/user/{uid}");
            if std::path::Path::new(&candidate).is_dir() {
                envs.push(("XDG_RUNTIME_DIR", candidate));
            }
        }
    }
    envs
}

fn run_pactl_with_timeout(
    args: &[&str],
    timeout: std::time::Duration,
    action_label: &str,
) -> Result<(std::process::ExitStatus, String, String)> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let mut cmd = Command::new("pactl");
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in pactl_runtime_env_overrides() {
        cmd.env(k, v);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| classify_audio_tool_spawn_error("pactl", &e))?;

    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_reader = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(ref mut pipe) = stdout {
            let _ = std::io::Read::take(pipe, 1024 * 1024).read_to_string(&mut buf);
        }
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(ref mut pipe) = stderr {
            let _ = std::io::Read::take(pipe, 1024 * 1024).read_to_string(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = out_reader.join().unwrap_or_default();
                let err_out = err_reader.join().unwrap_or_default();
                return Ok((status, out, err_out));
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_reader.join();
                let _ = err_reader.join();
                bail!("PulseAudio/PipeWire daemon timed out while running 'pactl {action_label}'.");
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_reader.join();
                let _ = err_reader.join();
                bail!("Failed to wait for 'pactl {action_label}': {e}");
            }
        }
    }
}

impl LinuxMicrophoneOutput {
    pub fn open(manager: &MicrophoneManager) -> Result<Self> {
        use std::time::{Duration, Instant};

        let init_deadline = Instant::now() + Duration::from_secs(5);
        let status = manager.probe_live_status()?;
        let mut loaded_module_ids = Vec::new();
        if !status.supported {
            // Sweep any orphaned PiuLink virtual audio modules before loading fresh ones.
            let _ = sweep_orphaned_audio_modules();
            for cmd in manager.plan_setup_commands() {
                if cmd.program == "pactl" {
                    let remaining = init_deadline
                        .saturating_duration_since(Instant::now())
                        .max(Duration::from_millis(100));
                    let arg_refs: Vec<&str> = cmd.args.iter().map(String::as_str).collect();
                    let action = cmd.args.join(" ");
                    let res = run_pactl_with_timeout(&arg_refs, remaining, &action);
                    let (status, out, stderr) = match res {
                        Ok(tuple) => tuple,
                        Err(err) => {
                            unload_modules_reverse(&loaded_module_ids);
                            return Err(err);
                        }
                    };
                    if !status.success() {
                        unload_modules_reverse(&loaded_module_ids);
                        let stderr = stderr.trim().to_string();
                        if is_daemon_unreachable_stderr(&stderr) {
                            return Err(classify_pactl_failure(
                                &action,
                                status.code(),
                                &stderr,
                            ));
                        }
                        let code_str = status
                            .code()
                            .map(|c| format!(" (exit code {c})"))
                            .unwrap_or_default();
                        let detail = if stderr.is_empty() {
                            String::new()
                        } else {
                            format!(": {stderr}")
                        };
                        bail!(
                            "Failed to create PulseAudio/PipeWire virtual microphone sink/source via 'pactl {action}'{code_str}{detail}."
                        );
                    }
                    if cmd.args.first().map(String::as_str) == Some("load-module") {
                        if let Some(id) = parse_loaded_module_id(&out) {
                            loaded_module_ids.push(id);
                        }
                    }
                }
            }
            if !manager.probe_live_status()?.supported {
                unload_modules_reverse(&loaded_module_ids);
                bail!(
                    "Failed to create PulseAudio/PipeWire virtual microphone source '{}': source is still unavailable after setup.",
                    manager.state().source_name
                );
            }
        }

        let pacat = manager.plan_pacat_command();
        let (child, stdin) =
            match spawn_and_verify_pacat(&pacat.program, &pacat.args, Duration::from_millis(25)) {
                Ok(pair) => pair,
                Err(err) => {
                    unload_modules_reverse(&loaded_module_ids);
                    return Err(err);
                }
            };
        Ok(Self {
            child,
            stdin: Some(stdin),
            device_name: DEFAULT_MIC_DESCRIPTION.replace('_', " "),
            loaded_module_ids,
        })
    }

    pub fn recording_device_name(&self) -> &str {
        &self.device_name
    }

    pub fn write_frame(&mut self, frame: &[u8]) -> Result<()> {
        use std::io::Write;
        if frame.len() != MIC_PCM_FRAME_BYTES {
            bail!("Invalid PCM frame size: {}", frame.len());
        }
        let Some(stdin) = self.stdin.as_mut() else {
            bail!("Linux microphone pipe is closed.");
        };
        stdin.write_all(frame)?;
        Ok(())
    }
}

impl Drop for LinuxMicrophoneOutput {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if !self.loaded_module_ids.is_empty() {
            unload_modules_reverse(&self.loaded_module_ids);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};
    use std::time::Duration;

    #[test]
    fn spawn_not_found_error_mentions_pulseaudio_utils() {
        let err = classify_audio_tool_spawn_error("pactl", &Error::new(ErrorKind::NotFound, "not found"));
        let msg = err.to_string();
        assert!(msg.contains("pactl"), "unexpected message: {msg}");
        assert!(msg.contains("pulseaudio-utils"), "unexpected message: {msg}");

        let err2 = classify_audio_tool_spawn_error("pacat", &Error::new(ErrorKind::NotFound, "not found"));
        let msg2 = err2.to_string();
        assert!(msg2.contains("pacat"), "unexpected message: {msg2}");
        assert!(msg2.contains("pulseaudio-utils"), "unexpected message: {msg2}");
    }

    #[test]
    fn pactl_failure_distinguishes_daemon_unreachable_vs_other_error() {
        let daemon_err = classify_pactl_failure(
            "list short sources",
            Some(1),
            "Connection failure: Connection refused\npa_context_connect() failed: Connection refused\n",
        );
        let daemon_msg = daemon_err.to_string();
        assert!(daemon_msg.contains("daemon is unreachable"), "unexpected: {daemon_msg}");

        let module_err = classify_pactl_failure(
            "load-module module-null-sink",
            Some(1),
            "Failure: Module initialization failed\n",
        );
        let module_msg = module_err.to_string();
        assert!(!module_msg.contains("daemon is unreachable"), "unexpected: {module_msg}");
        assert!(module_msg.contains("Module initialization failed"), "unexpected: {module_msg}");
    }

    #[test]
    fn spawn_and_verify_pacat_rejects_missing_binary_and_immediate_exit() {
        let missing = spawn_and_verify_pacat(
            "piulink-nonexistent-pacat-binary-xyz",
            &[],
            Duration::from_millis(5),
        );
        let missing_msg = missing.expect_err("missing binary must fail").to_string();
        assert!(missing_msg.contains("pulseaudio-utils"), "unexpected: {missing_msg}");

        #[cfg(windows)]
        let (prog, args) = (
            "cmd",
            vec!["/C".to_string(), "echo pacat-boom 1>&2 & exit /B 2".to_string()],
        );
        #[cfg(not(windows))]
        let (prog, args) = (
            "sh",
            vec!["-c".to_string(), "echo pacat-boom >&2; exit 2".to_string()],
        );

        let settle_budget = if cfg!(windows) {
            Duration::from_millis(200)
        } else {
            Duration::from_millis(80)
        };
        let exited = spawn_and_verify_pacat(prog, &args, settle_budget);
        let exited_msg = exited.expect_err("immediate exit must fail").to_string();
        assert!(exited_msg.contains("exited immediately"), "unexpected: {exited_msg}");
        assert!(exited_msg.contains("pacat-boom"), "unexpected: {exited_msg}");
    }

    #[test]
    fn parses_loaded_module_id_and_forces_c_locale_env() {
        assert_eq!(parse_loaded_module_id("42\n"), Some("42".to_string()));
        assert_eq!(parse_loaded_module_id("  108  "), Some("108".to_string()));
        assert_eq!(parse_loaded_module_id(""), None);
        assert_eq!(parse_loaded_module_id("Failure: No entity\n"), None);

        let envs = pactl_runtime_env_overrides();
        assert!(
            envs.iter().any(|(k, v)| *k == "LC_ALL" && v == "C"),
            "expected LC_ALL=C override in {envs:?}"
        );
    }
}
