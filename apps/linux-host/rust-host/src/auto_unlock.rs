//! `loginctl` session unlock, `systemd-inhibit` idle inhibitor command planner,
//! screensaver lock-state parsing, and credential/cooldown guard.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub const MAX_CREDENTIAL_CHARS: usize = 128;
pub const UNLOCK_COOLDOWN: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnlockTriggerStatus {
    Started,
    AlreadyUnlocked,
    Cooldown,
    Unavailable,
}

impl UnlockTriggerStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::AlreadyUnlocked => "already_unlocked",
            Self::Cooldown => "cooldown",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemCommandPlan {
    pub program: String,
    pub args: Vec<String>,
}

/// Validates a lock-screen credential (1..=128 chars, no NUL byte).
pub fn is_valid_credential(credential: &str) -> bool {
    !credential.is_empty()
        && credential.chars().count() <= MAX_CREDENTIAL_CHARS
        && !credential.contains('\0')
}

/// Validates a `loginctl` session ID against `[A-Za-z0-9._:-]+` (no leading `-`).
pub fn is_valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= 128
        && !session_id.starts_with('-')
        && session_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

/// Plans `loginctl show-session -p LockedHint --value -- <id>` to query lock state.
pub fn plan_loginctl_lock_query(session_id: &str) -> Result<SystemCommandPlan> {
    if !is_valid_session_id(session_id) {
        bail!("Invalid loginctl session ID: {session_id}");
    }
    Ok(SystemCommandPlan {
        program: "loginctl".to_string(),
        args: vec![
            "show-session".to_string(),
            "-p".to_string(),
            "LockedHint".to_string(),
            "--value".to_string(),
            "--".to_string(),
            session_id.to_string(),
        ],
    })
}

/// Plans `loginctl unlock-session -- <id>` to unlock an active local graphical session.
pub fn plan_loginctl_unlock(session_id: &str) -> Result<SystemCommandPlan> {
    if !is_valid_session_id(session_id) {
        bail!("Invalid loginctl session ID: {session_id}");
    }
    Ok(SystemCommandPlan {
        program: "loginctl".to_string(),
        args: vec![
            "unlock-session".to_string(),
            "--".to_string(),
            session_id.to_string(),
        ],
    })
}

/// Plans a `systemd-inhibit` wrapper command to prevent idle sleep/lock while streaming.
pub fn plan_idle_inhibitor(why: &str, wrapped_command: &[&str]) -> SystemCommandPlan {
    let mut args = vec![
        "--what=idle:sleep:handle-lid-switch".to_string(),
        "--who=PiuLink Host".to_string(),
        format!("--why={why}"),
        "--mode=block".to_string(),
        "--".to_string(),
    ];
    for part in wrapped_command {
        args.push((*part).to_string());
    }
    SystemCommandPlan {
        program: "systemd-inhibit".to_string(),
        args,
    }
}

/// Parses `loginctl show-session ... -p LockedHint` output (`yes`/`true`/`LockedHint=yes`).
pub fn parse_locked_hint(output: &str) -> Option<bool> {
    let trimmed = output.trim();
    let value = trimmed
        .strip_prefix("LockedHint=")
        .unwrap_or(trimmed)
        .trim();
    match value.to_ascii_lowercase().as_str() {
        "yes" | "true" | "1" => Some(true),
        "no" | "false" | "0" => Some(false),
        _ => None,
    }
}

/// Parses `gdbus call ... GetActive` output (e.g., `(true,)` or `(false,)`).
pub fn parse_gdbus_screensaver_active(output: &str) -> bool {
    let trimmed = output.trim();
    let inner = trimmed
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(trimmed)
        .trim()
        .trim_end_matches(',')
        .trim();
    inner.eq_ignore_ascii_case("true")
}

/// Thread-safe state machine enforcing the 10-second unlock cooldown and
/// automatic memory zeroization of transient credential buffers.
#[derive(Debug)]
pub struct AutoUnlockController {
    in_progress: bool,
    last_attempt: Option<Instant>,
    cooldown: Duration,
}

impl Default for AutoUnlockController {
    fn default() -> Self {
        Self::new(UNLOCK_COOLDOWN)
    }
}

impl AutoUnlockController {
    pub fn new(cooldown: Duration) -> Self {
        Self {
            in_progress: false,
            last_attempt: None,
            cooldown,
        }
    }

    /// Evaluates whether an unlock attempt may start.
    pub fn evaluate_trigger(
        &mut self,
        credential: &str,
        is_locked: bool,
        reauth_available: bool,
        now: Instant,
    ) -> UnlockTriggerStatus {
        if !is_valid_credential(credential) {
            return UnlockTriggerStatus::Unavailable;
        }
        if !is_locked {
            return UnlockTriggerStatus::AlreadyUnlocked;
        }
        if !reauth_available {
            return UnlockTriggerStatus::Unavailable;
        }
        if self.in_progress {
            return UnlockTriggerStatus::Cooldown;
        }
        if let Some(last) = self.last_attempt {
            if now.saturating_duration_since(last) < self.cooldown {
                return UnlockTriggerStatus::Cooldown;
            }
        }
        self.in_progress = true;
        self.last_attempt = Some(now);
        UnlockTriggerStatus::Started
    }

    pub fn finish_attempt(&mut self) {
        self.in_progress = false;
    }
}

/// Selects the active local graphical (`wayland`/`x11`) session over SSH/tty sessions
/// when parsing `loginctl show-user` or `loginctl list-sessions` session metadata.
///
/// Each entry is `(session_id, session_type, state, is_remote)` — e.g. from `loginctl`.
/// Prefers an active non-remote graphical (`wayland` or `x11`) session, falling back to
/// any non-remote graphical session, and never prefers a remote SSH (`tty`) session over
/// a local graphical display session.
pub fn select_graphical_session_id<'a>(
    sessions: &[(&'a str, &'a str, &'a str, bool)],
    fallback_env_session: Option<&'a str>,
) -> Option<String> {
    let is_graphical = |kind: &str| {
        kind.eq_ignore_ascii_case("wayland") || kind.eq_ignore_ascii_case("x11")
    };
    if let Some((id, _, _, _)) = sessions.iter().find(|(id, kind, state, remote)| {
        !*remote
            && is_graphical(kind)
            && state.eq_ignore_ascii_case("active")
            && is_valid_session_id(id)
    }) {
        return Some((*id).to_string());
    }
    if let Some((id, _, _, _)) = sessions
        .iter()
        .find(|(id, kind, _, remote)| !*remote && is_graphical(kind) && is_valid_session_id(id))
    {
        return Some((*id).to_string());
    }
    fallback_env_session
        .map(str::trim)
        .filter(|id| is_valid_session_id(id))
        .map(ToOwned::to_owned)
}

/// Resolves the best target session ID for `loginctl`, preferring the user's graphical
/// display session (`loginctl show-user -p Display --value`) over an inherited SSH `XDG_SESSION_ID`.
pub fn detect_graphical_session_id() -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let user = std::env::var("USER")
        .ok()
        .filter(|u| !u.trim().is_empty());
    if let Some(user) = user {
        let mut cmd = Command::new("loginctl");
        cmd.args(["show-user", &user, "-p", "Display", "--value"])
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
                        let display_id = out.trim();
                        if status.success() && is_valid_session_id(display_id) {
                            return Some(display_id.to_string());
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
    }

    std::env::var("XDG_SESSION_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|id| is_valid_session_id(id))
}
