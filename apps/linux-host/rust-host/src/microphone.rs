//! PipeWire / PulseAudio (`pactl` / `wpctl` / `pacat`) virtual microphone
//! sink/source routing planner, lease tracker, and state persistence.

use crate::host_state::{now_epoch_secs, write_atomic_private};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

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
    /// with a bounded 2-second timeout.
    pub fn query_live_status(&self) -> MicrophoneStatus {
        use std::io::Read;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        let mut cmd = Command::new("pactl");
        cmd.args(["list", "short", "sources"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Ok(mut child) = cmd.spawn() {
            let mut stdout = child.stdout.take();
            let reader = std::thread::spawn(move || {
                let mut buf = String::new();
                if let Some(ref mut pipe) = stdout {
                    let _ = pipe.read_to_string(&mut buf);
                }
                buf
            });
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        let out = reader.join().unwrap_or_default();
                        if status.success() {
                            return self.status_from_pactl(&out);
                        }
                        break;
                    }
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = reader.join();
                        break;
                    }
                }
            }
        }
        MicrophoneStatus {
            supported: false,
            in_use: false,
            sink: self.state.sink_name.clone(),
            source: self.state.source_name.clone(),
        }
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
}

impl LinuxMicrophoneOutput {
    pub fn open(manager: &MicrophoneManager) -> Result<Self> {
        use std::process::{Command, Stdio};

        let status = manager.query_live_status();
        if !status.supported {
            for cmd in manager.plan_setup_commands() {
                if cmd.program == "pactl" {
                    let _ = Command::new(&cmd.program)
                        .args(&cmd.args)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
            }
            if !manager.query_live_status().supported {
                bail!(
                    "PulseAudio/PipeWire virtual microphone source '{}' is unavailable.",
                    manager.state().source_name
                );
            }
        }

        let pacat = manager.plan_pacat_command();
        let mut child = Command::new(&pacat.program)
            .args(&pacat.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("failed to spawn {}", pacat.program))?;
        let stdin = child
            .stdin
            .take()
            .context("pacat process did not provide stdin pipe")?;
        Ok(Self {
            child,
            stdin: Some(stdin),
            device_name: DEFAULT_MIC_DESCRIPTION.replace('_', " "),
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
    }
}
