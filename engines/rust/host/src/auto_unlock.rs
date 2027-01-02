#![cfg(windows)]

use std::{
    env,
    fs,
    path::PathBuf,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MAX_CREDENTIAL_CHARS: usize = 128;
const COOLDOWN: Duration = Duration::from_secs(10);
const AUTO_UNLOCK_ENV: &str = "PIULINK_AUTO_UNLOCK_AGENT";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Started,
    AlreadyUnlocked,
    Cooldown,
    Unavailable,
}

impl Outcome {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::AlreadyUnlocked => "already_unlocked",
            Self::Cooldown => "cooldown",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Default)]
struct GuardState {
    in_progress: bool,
    last_attempt: Option<Instant>,
}

impl GuardState {
    fn try_begin(&mut self, now: Instant) -> bool {
        if self.in_progress
            || self
                .last_attempt
                .is_some_and(|prev| now.saturating_duration_since(prev) < COOLDOWN)
        {
            return false;
        }
        self.in_progress = true;
        self.last_attempt = Some(now);
        true
    }

    fn finish(&mut self) {
        self.in_progress = false;
    }
}

static GUARD: Mutex<GuardState> = Mutex::new(GuardState {
    in_progress: false,
    last_attempt: None,
});

struct ActiveGuard;

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = GUARD.lock() {
            guard.finish();
        }
    }
}

pub(crate) fn valid_credential(credential: &str) -> bool {
    !credential.is_empty()
        && credential.encode_utf16().count() <= MAX_CREDENTIAL_CHARS
        && !credential.contains('\0')
}

fn parse_env_toggle(value: Option<&str>) -> Option<bool> {
    let trimmed = value?.trim();
    if trimmed.eq_ignore_ascii_case("0")
        || trimmed.eq_ignore_ascii_case("false")
        || trimmed.eq_ignore_ascii_case("off")
        || trimmed.eq_ignore_ascii_case("no")
    {
        return Some(false);
    }
    if trimmed.eq_ignore_ascii_case("1")
        || trimmed.eq_ignore_ascii_case("true")
        || trimmed.eq_ignore_ascii_case("on")
        || trimmed.eq_ignore_ascii_case("yes")
    {
        return Some(true);
    }
    None
}

pub(crate) fn env_toggle() -> Option<bool> {
    parse_env_toggle(env::var(AUTO_UNLOCK_ENV).ok().as_deref())
}

pub(crate) fn parse_prefs_auto_unlock_enabled(raw: &str) -> Option<bool> {
    let val: serde_json::Value = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
    val.get("autoUnlockEnabled")
        .and_then(|v| v.as_bool())
        .or_else(|| val.get("autoUnlockAgent").and_then(|v| v.as_bool()))
}

fn resolve_auto_unlock_enabled(env_value: Option<&str>, prefs_json: Option<&str>) -> bool {
    if let Some(enabled) = parse_env_toggle(env_value) {
        return enabled;
    }
    if let Some(enabled) = prefs_json.and_then(parse_prefs_auto_unlock_enabled) {
        return enabled;
    }
    false
}

fn host_prefs_path() -> Option<PathBuf> {
    let base = env::var_os("PIULINK_PROFILE_LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .or_else(|| env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()))?;
    Some(
        PathBuf::from(base)
            .join("PiuLink")
            .join("RustHost")
            .join("host-prefs.json"),
    )
}

pub(crate) fn auto_unlock_agent_enabled() -> bool {
    let env_val = env::var(AUTO_UNLOCK_ENV).ok();
    let prefs_raw = if parse_env_toggle(env_val.as_deref()).is_some() {
        None
    } else {
        host_prefs_path().and_then(|p| fs::read_to_string(p).ok())
    };
    resolve_auto_unlock_enabled(env_val.as_deref(), prefs_raw.as_deref())
}

pub(crate) fn can_auto_unlock() -> bool {
    // Require the console session itself to be locked so a UAC elevation prompt
    // on an unlocked desktop never triggers auto-unlock or blind Space injection.
    auto_unlock_agent_enabled() && crate::media::session_locked()
}

pub(crate) fn trigger(credential: Zeroizing<String>) -> Outcome {
    if !valid_credential(&credential) {
        return Outcome::Unavailable;
    }
    if !auto_unlock_agent_enabled() {
        eprintln!("Auto-unlock unavailable: disabled by autoUnlockEnabled setting");
        return Outcome::Unavailable;
    }
    if !can_auto_unlock() {
        return Outcome::AlreadyUnlocked;
    }
    if !crate::secure_input_client::configured() {
        eprintln!("Auto-unlock unavailable: secure input broker not configured");
        return Outcome::Unavailable;
    }
    {
        let mut guard = GUARD.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.try_begin(Instant::now()) {
            return Outcome::Cooldown;
        }
    }
    if thread::Builder::new()
        .name("piulink-auto-unlock".into())
        .spawn(move || {
            let _guard = ActiveGuard;
            run_sequence(credential);
        })
        .is_err()
    {
        if let Ok(mut guard) = GUARD.lock() {
            guard.finish();
        }
        return Outcome::Unavailable;
    }
    Outcome::Started
}

fn send_with_transient_retry(
    mut op: impl FnMut() -> Result<(), anyhow::Error>,
    label: &str,
) -> bool {
    const BACKOFF_MS: [u64; 3] = [30, 80, 180];
    for (idx, delay) in BACKOFF_MS.iter().enumerate() {
        match op() {
            Ok(()) => return true,
            Err(err) => {
                if idx + 1 == BACKOFF_MS.len() {
                    eprintln!("Auto-unlock transient {label} failed after retries: {err}");
                    return false;
                }
                thread::sleep(Duration::from_millis(*delay));
            }
        }
    }
    false
}

fn clear_caps_lock_if_needed(
    caps_cleared: &mut bool,
    is_caps_on: impl FnOnce() -> bool,
    mut toggle_caps: impl FnMut() -> bool,
) -> bool {
    if *caps_cleared || !is_caps_on() {
        return true;
    }
    if toggle_caps() {
        *caps_cleared = true;
        true
    } else {
        false
    }
}

fn run_sequence(credential: Zeroizing<String>) {
    let mut caps_cleared = false;
    for attempt in 0..2 {
        if !can_auto_unlock() {
            return;
        }
        eprintln!("Auto-unlock: starting unlock sequence (attempt {})", attempt + 1);
        crate::secure_input_client::reset_connection();
        crate::display_power::wake();
        let _ = crate::secure_input_client::wake_display();
        thread::sleep(Duration::from_millis(if attempt == 0 { 500 } else { 700 }));
        if !can_auto_unlock() {
            return;
        }
        if !send_with_transient_retry(
            || crate::input::send_desktop_vk(0x20),
            "curtain dismiss",
        ) {
            continue;
        }
        thread::sleep(Duration::from_millis(750));
        if !can_auto_unlock() {
            return;
        }
        // Clear any pre-existing characters of arbitrary length via Ctrl+A then Backspace,
        // followed by brief Backspace taps in case the prompt ignored Ctrl+A.
        let _ = crate::input::send_secure_ctrl_a();
        thread::sleep(Duration::from_millis(30));
        let mut bs_ok = true;
        for _ in 0..8 {
            if !send_with_transient_retry(|| crate::input::send_secure_vk(0x08), "backspace") {
                bs_ok = false;
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        if !bs_ok {
            continue;
        }
        thread::sleep(Duration::from_millis(100));
        if !can_auto_unlock() {
            return;
        }
        if !clear_caps_lock_if_needed(
            &mut caps_cleared,
            crate::input::is_caps_lock_on,
            || {
                let ok = send_with_transient_retry(
                    || crate::input::send_secure_vk(crate::input::VK_CAPITAL_CODE),
                    "disable caps lock",
                );
                if ok {
                    thread::sleep(Duration::from_millis(30));
                }
                ok
            },
        ) {
            continue;
        }
        // A failed write can include a partial credential. Never append a retry.
        if crate::input::send_secure_text(&credential).is_err() {
            eprintln!("Auto-unlock: input incomplete, cancelling this request");
            return;
        }
        thread::sleep(Duration::from_millis(180));
        if !can_auto_unlock() {
            eprintln!("Auto-unlock: session unlocked after credential entry");
            return;
        }
        if !send_with_transient_retry(|| crate::input::send_secure_vk(0x0D), "submit enter") {
            continue;
        }
        for _ in 0..12 {
            thread::sleep(Duration::from_millis(200));
            if !can_auto_unlock() {
                eprintln!("Auto-unlock: session unlocked");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_unlock_credentials_without_leaking() {
        assert!(!valid_credential(""));
        assert!(!valid_credential("abc\0def"));
        assert!(valid_credential("042001"));
        let max_len = "a".repeat(MAX_CREDENTIAL_CHARS);
        assert!(valid_credential(&max_len));
        let over_len = "a".repeat(MAX_CREDENTIAL_CHARS + 1);
        assert!(!valid_credential(&over_len));
        assert!(valid_credential(&"💬".repeat(64)));
        assert!(!valid_credential(&"💬".repeat(65)));
    }

    #[test]
    fn guard_enforces_in_progress_and_cooldown() {
        let mut guard = GuardState::default();
        let t0 = Instant::now();
        assert!(guard.try_begin(t0));
        assert!(!guard.try_begin(t0 + Duration::from_secs(1)));
        guard.finish();
        assert!(!guard.try_begin(t0 + Duration::from_secs(5)));
        assert!(guard.try_begin(t0 + COOLDOWN + Duration::from_millis(1)));
    }

    #[test]
    fn auto_unlock_toggle_parses_env_and_prefs_with_safe_default() {
        assert_eq!(parse_env_toggle(None), None);
        assert_eq!(parse_env_toggle(Some("")), None);
        assert_eq!(parse_env_toggle(Some("maybe")), None);
        assert_eq!(parse_env_toggle(Some("0")), Some(false));
        assert_eq!(parse_env_toggle(Some(" false ")), Some(false));
        assert_eq!(parse_env_toggle(Some("1")), Some(true));
        assert_eq!(parse_env_toggle(Some("TRUE")), Some(true));

        assert_eq!(parse_prefs_auto_unlock_enabled(r#"{"autoUnlockEnabled":false}"#), Some(false));
        assert_eq!(parse_prefs_auto_unlock_enabled("\u{feff}{\"autoUnlockEnabled\":true}"), Some(true));
        // Legacy key compatibility and precedence of autoUnlockEnabled over autoUnlockAgent.
        assert_eq!(parse_prefs_auto_unlock_enabled(r#"{"autoUnlockAgent":false}"#), Some(false));
        assert_eq!(parse_prefs_auto_unlock_enabled("\u{feff}{\"autoUnlockAgent\":true}"), Some(true));
        assert_eq!(
            parse_prefs_auto_unlock_enabled(r#"{"autoUnlockEnabled":false,"autoUnlockAgent":true}"#),
            Some(false)
        );
        assert_eq!(parse_prefs_auto_unlock_enabled(r#"{"sessionGuardian":false}"#), None);
        assert_eq!(parse_prefs_auto_unlock_enabled("not json"), None);

        // Safe default is disabled when neither env nor preference key is present.
        assert!(!resolve_auto_unlock_enabled(None, None));
        assert!(!resolve_auto_unlock_enabled(None, Some(r#"{"sessionGuardian":false}"#)));
        assert!(resolve_auto_unlock_enabled(None, Some(r#"{"autoUnlockEnabled":true}"#)));
        // Preferences disable when env is unset or unrecognized.
        assert!(!resolve_auto_unlock_enabled(None, Some(r#"{"autoUnlockEnabled":false}"#)));
        assert!(!resolve_auto_unlock_enabled(None, Some(r#"{"autoUnlockAgent":false}"#)));
        assert!(!resolve_auto_unlock_enabled(Some("invalid"), Some(r#"{"autoUnlockEnabled":false}"#)));
        // Explicit env overrides preferences.
        assert!(!resolve_auto_unlock_enabled(Some("0"), Some(r#"{"autoUnlockEnabled":true}"#)));
        assert!(resolve_auto_unlock_enabled(Some("1"), Some(r#"{"autoUnlockEnabled":false}"#)));
    }

    #[test]
    fn trigger_and_can_auto_unlock_respect_env_disable() {
        let prev = env::var_os(AUTO_UNLOCK_ENV);
        env::set_var(AUTO_UNLOCK_ENV, "0");
        let can = can_auto_unlock();
        let outcome = trigger(Zeroizing::new("123456".into()));
        match prev {
            Some(v) => env::set_var(AUTO_UNLOCK_ENV, v),
            None => env::remove_var(AUTO_UNLOCK_ENV),
        }
        assert!(!can);
        assert_eq!(outcome, Outcome::Unavailable);
    }

    #[test]
    fn clear_caps_lock_if_needed_toggles_once_when_active() {
        let mut cleared = false;
        let mut toggles = 0usize;

        // Caps Lock OFF: no toggle.
        assert!(clear_caps_lock_if_needed(&mut cleared, || false, || {
            toggles += 1;
            true
        }));
        assert!(!cleared);
        assert_eq!(toggles, 0);

        // Caps Lock ON, toggle fails: remains uncleared so retry can try again.
        assert!(!clear_caps_lock_if_needed(&mut cleared, || true, || {
            toggles += 1;
            false
        }));
        assert!(!cleared);
        assert_eq!(toggles, 1);

        // Caps Lock ON, toggle succeeds: marks cleared.
        assert!(clear_caps_lock_if_needed(&mut cleared, || true, || {
            toggles += 1;
            true
        }));
        assert!(cleared);
        assert_eq!(toggles, 2);

        // Subsequent retry does not double-toggle even if GetKeyState lags.
        assert!(clear_caps_lock_if_needed(&mut cleared, || true, || {
            toggles += 1;
            true
        }));
        assert_eq!(toggles, 2);
    }
}
