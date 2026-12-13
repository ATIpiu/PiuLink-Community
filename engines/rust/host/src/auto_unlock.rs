#![cfg(windows)]

use std::{
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MAX_CREDENTIAL_CHARS: usize = 128;
const COOLDOWN: Duration = Duration::from_secs(10);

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

fn session_has_signed_in_user() -> bool {
    unsafe {
        use windows_sys::Win32::System::RemoteDesktop::{
            WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName,
            WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION,
        };
        let mut buffer = std::ptr::null_mut();
        let mut bytes = 0u32;
        if WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSUserName,
            &mut buffer,
            &mut bytes,
        ) == 0
            || buffer.is_null()
        {
            return false;
        }
        let has_user = bytes >= 2 && *(buffer as *const u16) != 0;
        WTSFreeMemory(buffer.cast());
        has_user
    }
}

fn can_auto_unlock_state(locked: bool, prelogin: bool, secure_desktop: bool, signed_in: bool) -> bool {
    locked || (prelogin && secure_desktop && !signed_in)
}

pub(crate) fn can_auto_unlock() -> bool {
    can_auto_unlock_state(
        crate::media::session_locked(),
        std::env::var_os("PIULINK_PRELOGIN_ADMIN_TOKEN").is_some(),
        crate::media::secure_desktop_active(),
        session_has_signed_in_user(),
    )
}

pub(crate) fn trigger(credential: Zeroizing<String>) -> Outcome {
    if !valid_credential(&credential) {
        return Outcome::Unavailable;
    }
    if !can_auto_unlock() {
        return Outcome::AlreadyUnlocked;
    }
    if !crate::secure_input_client::configured() {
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

fn run_sequence(credential: Zeroizing<String>) {
    for attempt in 0..2 {
        if !can_auto_unlock() {
            return;
        }
        crate::display_power::wake();
        let _ = crate::secure_input_client::wake_display();
        thread::sleep(Duration::from_millis(if attempt == 0 { 280 } else { 320 }));
        if !can_auto_unlock() {
            return;
        }
        if let Err(err) = crate::input::send_secure_vk(0x20) {
            eprintln!("Auto-unlock curtain dismiss could not be delivered: {err}");
            return;
        }
        thread::sleep(Duration::from_millis(650));
        if !can_auto_unlock() {
            return;
        }
        for _ in 0..2 {
            if crate::input::send_secure_vk(0x08).is_err() {
                return;
            }
        }
        thread::sleep(Duration::from_millis(80));
        if !can_auto_unlock() {
            return;
        }
        if let Err(err) = crate::input::send_secure_text(&credential) {
            eprintln!("Auto-unlock credential input rejected: {err}");
            return;
        }
        thread::sleep(Duration::from_millis(120));
        if !can_auto_unlock() {
            return;
        }
        if crate::input::send_secure_vk(0x0D).is_err() {
            return;
        }
        for _ in 0..10 {
            thread::sleep(Duration::from_millis(200));
            if !can_auto_unlock() {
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
    fn adopted_prelogin_worker_does_not_auto_unlock_uac_after_sign_in() {
        // Before sign-in at boot Winlogon: prelogin + secure_desktop allows auto-unlock.
        assert!(can_auto_unlock_state(false, true, true, false));
        // After sign-in on a UAC prompt (secure_desktop=true, locked=false, signed_in=true): must NOT auto-unlock.
        assert!(!can_auto_unlock_state(false, true, true, true));
        // Real Lock Screen after sign-in: must allow auto-unlock.
        assert!(can_auto_unlock_state(true, true, true, true));
        assert!(can_auto_unlock_state(true, false, true, true));
    }
}
