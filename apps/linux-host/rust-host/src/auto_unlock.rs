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

fn run_short_command(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(ref mut pipe) = stdout {
            let _ = pipe.read_to_string(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = reader.join().unwrap_or_default();
                return if status.success() { Some(out) } else { None };
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
    }
}

/// Probes the live Linux session lock state via `loginctl show-session -p LockedHint`
/// and falls back to D-Bus screensaver `GetActive` probes (`gdbus`).
/// Mirrors `LinuxAutoUnlock.cs:IsScreenLocked`.
pub fn is_screen_locked() -> bool {
    if let Some(session_id) = detect_graphical_session_id() {
        if let Ok(plan) = plan_loginctl_lock_query(&session_id) {
            let arg_refs: Vec<&str> = plan.args.iter().map(String::as_str).collect();
            if let Some(out) = run_short_command(&plan.program, &arg_refs, Duration::from_secs(1)) {
                if let Some(locked) = parse_locked_hint(&out) {
                    return locked;
                }
            }
        }
    }

    const SCREENSAVERS: &[(&str, &str)] = &[
        ("org.freedesktop.ScreenSaver", "/ScreenSaver"),
        ("org.gnome.ScreenSaver", "/org/gnome/ScreenSaver"),
        ("org.cinnamon.ScreenSaver", "/org/cinnamon/ScreenSaver"),
        ("org.mate.ScreenSaver", "/org/mate/ScreenSaver"),
        ("org.xfce.ScreenSaver", "/org/xfce/ScreenSaver"),
    ];
    for (dest, path) in SCREENSAVERS {
        let method = format!("{dest}.GetActive");
        let args = [
            "call",
            "--session",
            "--dest",
            dest,
            "--object-path",
            path,
            "--method",
            &method,
        ];
        if let Some(out) = run_short_command("gdbus", &args, Duration::from_secs(1)) {
            if parse_gdbus_screensaver_active(&out) {
                return true;
            }
        }
    }
    false
}

/// Triggers an asynchronous session unlock attempt guarded by `AutoUnlockController`
/// (10-second cooldown, credential validation, zeroized credential memory).
pub fn trigger_unlock(
    controller: &std::sync::Arc<std::sync::Mutex<AutoUnlockController>>,
    credential: &str,
    locked_override: Option<bool>,
) -> UnlockTriggerStatus {
    let locked = locked_override.unwrap_or_else(is_screen_locked);
    let session_id = detect_graphical_session_id();
    let reauth_available = session_id.is_some();

    let status = {
        let mut guard = controller.lock().unwrap_or_else(|e| e.into_inner());
        guard.evaluate_trigger(credential, locked, reauth_available, Instant::now())
    };
    if status != UnlockTriggerStatus::Started {
        return status;
    }

    let secret = zeroize::Zeroizing::new(credential.to_string());
    let ctrl_ref = controller.clone();
    let target_session = session_id.unwrap_or_default();
    let spawned = std::thread::Builder::new()
        .name("piulink-linux-auto-unlock".to_string())
        .spawn(move || {
            #[cfg(target_os = "linux")]
            let unlocked_via_gdm = gdm_sdbus_unlock::try_gdm_reauthenticate_unlock(
                &target_session,
                &secret,
            );
            #[cfg(not(target_os = "linux"))]
            let unlocked_via_gdm = false;

            if !unlocked_via_gdm {
                if let Ok(plan) = plan_loginctl_unlock(&target_session) {
                    let arg_refs: Vec<&str> = plan.args.iter().map(String::as_str).collect();
                    if run_short_command(&plan.program, &arg_refs, Duration::from_secs(3)).is_none()
                    {
                        eprintln!(
                            "[piulink-linux-host] auto-unlock did not unlock session {target_session}"
                        );
                    }
                }
            }
            if let Ok(mut guard) = ctrl_ref.lock() {
                guard.finish_attempt();
            }
        });

    if spawned.is_err() {
        if let Ok(mut guard) = controller.lock() {
            guard.finish_attempt();
        }
        return UnlockTriggerStatus::Unavailable;
    }
    UnlockTriggerStatus::Started
}

#[cfg(target_os = "linux")]
mod gdm_sdbus_unlock {
    use super::{is_screen_locked, run_short_command};
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::mem::transmute;
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};
    use zeroize::Zeroizing;

    const CALL_TIMEOUT_USEC: u64 = 2_000_000;
    const GDM_SVC: &CStr = c"org.gnome.DisplayManager";
    const GDM_MGR_PATH: &CStr = c"/org/gnome/DisplayManager/Manager";
    const GDM_MGR_IFACE: &CStr = c"org.gnome.DisplayManager.Manager";
    const GDM_VERIFIER_PATH: &str = "/org/gnome/DisplayManager/Session";
    const GDM_VERIFIER_PATH_C: &CStr = c"/org/gnome/DisplayManager/Session";
    const GDM_VERIFIER_IFACE: &CStr = c"org.gnome.DisplayManager.UserVerifier";
    const GDM_SERVICE_NAME: &CStr = c"gdm-password";

    #[allow(non_snake_case)]
    struct LibSystemdGdm {
        sd_bus_open_system: unsafe extern "C" fn(*mut *mut c_void) -> c_int,
        sd_bus_new: unsafe extern "C" fn(*mut *mut c_void) -> c_int,
        sd_bus_set_address: unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int,
        sd_bus_set_method_call_timeout: unsafe extern "C" fn(*mut c_void, u64) -> c_int,
        sd_bus_start: unsafe extern "C" fn(*mut c_void) -> c_int,
        sd_bus_flush_close_unref: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        sd_bus_message_new_method_call: unsafe extern "C" fn(
            *mut c_void,
            *mut *mut c_void,
            *const c_char,
            *const c_char,
            *const c_char,
            *const c_char,
        ) -> c_int,
        sd_bus_message_sensitive: unsafe extern "C" fn(*mut c_void) -> c_int,
        sd_bus_message_append_basic:
            unsafe extern "C" fn(*mut c_void, c_char, *const c_void) -> c_int,
        sd_bus_message_read_basic:
            unsafe extern "C" fn(*mut c_void, c_char, *mut c_void) -> c_int,
        sd_bus_message_unref: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        sd_bus_call: unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            u64,
            *mut c_void,
            *mut *mut c_void,
        ) -> c_int,
        sd_bus_process: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int,
        sd_bus_wait: unsafe extern "C" fn(*mut c_void, u64) -> c_int,
        sd_bus_message_is_signal:
            unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
        sd_bus_message_get_path: unsafe extern "C" fn(*mut c_void) -> *const c_char,
        sd_bus_message_get_member: unsafe extern "C" fn(*mut c_void) -> *const c_char,
        sd_session_get_service: unsafe extern "C" fn(*const c_char, *mut *mut c_char) -> c_int,
    }

    unsafe impl Send for LibSystemdGdm {}
    unsafe impl Sync for LibSystemdGdm {}

    fn libsystemd_gdm() -> Option<&'static LibSystemdGdm> {
        static LIB: OnceLock<Option<LibSystemdGdm>> = OnceLock::new();
        LIB.get_or_init(|| unsafe {
            let raw = libc::dlopen(c"libsystemd.so.0".as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
            if raw.is_null() {
                return None;
            }
            macro_rules! sym {
                ($name:literal) => {{
                    let p = libc::dlsym(raw, $name.as_ptr());
                    if p.is_null() {
                        let _ = libc::dlclose(raw);
                        return None;
                    }
                    transmute(p)
                }};
            }
            Some(LibSystemdGdm {
                sd_bus_open_system: sym!(c"sd_bus_open_system"),
                sd_bus_new: sym!(c"sd_bus_new"),
                sd_bus_set_address: sym!(c"sd_bus_set_address"),
                sd_bus_set_method_call_timeout: sym!(c"sd_bus_set_method_call_timeout"),
                sd_bus_start: sym!(c"sd_bus_start"),
                sd_bus_flush_close_unref: sym!(c"sd_bus_flush_close_unref"),
                sd_bus_message_new_method_call: sym!(c"sd_bus_message_new_method_call"),
                sd_bus_message_sensitive: sym!(c"sd_bus_message_sensitive"),
                sd_bus_message_append_basic: sym!(c"sd_bus_message_append_basic"),
                sd_bus_message_read_basic: sym!(c"sd_bus_message_read_basic"),
                sd_bus_message_unref: sym!(c"sd_bus_message_unref"),
                sd_bus_call: sym!(c"sd_bus_call"),
                sd_bus_process: sym!(c"sd_bus_process"),
                sd_bus_wait: sym!(c"sd_bus_wait"),
                sd_bus_message_is_signal: sym!(c"sd_bus_message_is_signal"),
                sd_bus_message_get_path: sym!(c"sd_bus_message_get_path"),
                sd_bus_message_get_member: sym!(c"sd_bus_message_get_member"),
                sd_session_get_service: sym!(c"sd_session_get_service"),
            })
        })
        .as_ref()
    }

    struct BusGuard(*mut c_void, &'static LibSystemdGdm);
    impl Drop for BusGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { (self.1.sd_bus_flush_close_unref)(self.0) };
            }
        }
    }

    struct MsgGuard(*mut c_void, &'static LibSystemdGdm);
    impl Drop for MsgGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { (self.1.sd_bus_message_unref)(self.0) };
            }
        }
    }

    pub(super) fn try_gdm_reauthenticate_unlock(
        session_id: &str,
        credential: &Zeroizing<String>,
    ) -> bool {
        if session_id.is_empty() {
            return false;
        }
        let Some(lib) = libsystemd_gdm() else {
            return false;
        };
        let Ok(sid_c) = CString::new(session_id) else {
            return false;
        };
        // Check if session belongs to GDM even when XDG_CURRENT_DESKTOP is absent from environ.
        let mut svc_raw: *mut c_char = null_mut();
        let is_gdm = unsafe { (lib.sd_session_get_service)(sid_c.as_ptr(), &mut svc_raw) } >= 0
            && !svc_raw.is_null()
            && {
                let s = unsafe { CStr::from_ptr(svc_raw) }
                    .to_string_lossy()
                    .into_owned();
                unsafe { libc::free(svc_raw.cast()) };
                s.starts_with("gdm-")
            };
        if !is_gdm {
            return false;
        }

        let username = std::env::var("USER")
            .ok()
            .filter(|u| !u.trim().is_empty())
            .or_else(|| {
                run_short_command(
                    "loginctl",
                    &["show-session", "-p", "Name", "--value", "--", session_id],
                    Duration::from_secs(1),
                )
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            });
        let Some(username) = username else {
            return false;
        };
        let Ok(username_c) = CString::new(username.as_str()) else {
            return false;
        };

        let mut sys_raw = null_mut();
        if unsafe { (lib.sd_bus_open_system)(&mut sys_raw) } < 0 || sys_raw.is_null() {
            return false;
        }
        unsafe { (lib.sd_bus_set_method_call_timeout)(sys_raw, CALL_TIMEOUT_USEC) };
        let system = BusGuard(sys_raw, lib);

        let mut open_call = null_mut();
        if unsafe {
            (lib.sd_bus_message_new_method_call)(
                system.0,
                &mut open_call,
                GDM_SVC.as_ptr(),
                GDM_MGR_PATH.as_ptr(),
                GDM_MGR_IFACE.as_ptr(),
                c"OpenReauthenticationChannel".as_ptr(),
            )
        } < 0
        {
            return false;
        }
        let open_msg = MsgGuard(open_call, lib);
        if unsafe {
            (lib.sd_bus_message_append_basic)(open_msg.0, b's' as c_char, username_c.as_ptr().cast())
        } < 0
        {
            return false;
        }
        let mut open_reply_raw = null_mut();
        if unsafe {
            (lib.sd_bus_call)(
                system.0,
                open_msg.0,
                CALL_TIMEOUT_USEC,
                null_mut(),
                &mut open_reply_raw,
            )
        } < 0
            || open_reply_raw.is_null()
        {
            return false;
        }
        let open_reply = MsgGuard(open_reply_raw, lib);
        let mut addr_ptr: *const c_char = null();
        if unsafe {
            (lib.sd_bus_message_read_basic)(open_reply.0, b's' as c_char, (&raw mut addr_ptr).cast())
        } <= 0
            || addr_ptr.is_null()
        {
            return false;
        }
        let addr = unsafe { CStr::from_ptr(addr_ptr) };
        if !addr.to_string_lossy().starts_with("unix:") {
            return false;
        }

        let mut peer_raw = null_mut();
        if unsafe { (lib.sd_bus_new)(&mut peer_raw) } < 0 || peer_raw.is_null() {
            return false;
        }
        let peer = BusGuard(peer_raw, lib);
        if unsafe { (lib.sd_bus_set_address)(peer.0, addr_ptr) } < 0
            || unsafe { (lib.sd_bus_set_method_call_timeout)(peer.0, CALL_TIMEOUT_USEC) } < 0
            || unsafe { (lib.sd_bus_start)(peer.0) } < 0
        {
            return false;
        }

        let mut begin_call = null_mut();
        if unsafe {
            (lib.sd_bus_message_new_method_call)(
                peer.0,
                &mut begin_call,
                null(),
                GDM_VERIFIER_PATH_C.as_ptr(),
                GDM_VERIFIER_IFACE.as_ptr(),
                c"BeginVerificationForUser".as_ptr(),
            )
        } < 0
        {
            return false;
        }
        let begin_msg = MsgGuard(begin_call, lib);
        if unsafe {
            (lib.sd_bus_message_append_basic)(
                begin_msg.0,
                b's' as c_char,
                GDM_SERVICE_NAME.as_ptr().cast(),
            )
        } < 0
            || unsafe {
                (lib.sd_bus_message_append_basic)(
                    begin_msg.0,
                    b's' as c_char,
                    username_c.as_ptr().cast(),
                )
            } < 0
        {
            return false;
        }
        let mut begin_reply = null_mut();
        if unsafe {
            (lib.sd_bus_call)(
                peer.0,
                begin_msg.0,
                CALL_TIMEOUT_USEC,
                null_mut(),
                &mut begin_reply,
            )
        } < 0
        {
            return false;
        }
        if !begin_reply.is_null() {
            drop(MsgGuard(begin_reply, lib));
        }

        let deadline = Instant::now() + Duration::from_secs(15);
        let mut answered = false;
        while Instant::now() < deadline {
            let mut raw_sig = null_mut();
            let rc = unsafe { (lib.sd_bus_process)(peer.0, &mut raw_sig) };
            let sig = MsgGuard(raw_sig, lib);
            if rc < 0 {
                break;
            }
            if rc == 0 {
                if unsafe { (lib.sd_bus_wait)(peer.0, 100_000) } < 0 {
                    break;
                }
                continue;
            }
            if sig.0.is_null()
                || unsafe {
                    (lib.sd_bus_message_is_signal)(sig.0, GDM_VERIFIER_IFACE.as_ptr(), null())
                } == 0
            {
                continue;
            }
            let path_ptr = unsafe { (lib.sd_bus_message_get_path)(sig.0) };
            if path_ptr.is_null()
                || unsafe { CStr::from_ptr(path_ptr) }.to_str() != Ok(GDM_VERIFIER_PATH)
            {
                continue;
            }
            let mut svc_ptr: *const c_char = null();
            if unsafe {
                (lib.sd_bus_message_read_basic)(sig.0, b's' as c_char, (&raw mut svc_ptr).cast())
            } <= 0
                || svc_ptr.is_null()
                || unsafe { CStr::from_ptr(svc_ptr) } != GDM_SERVICE_NAME
            {
                continue;
            }
            let member_ptr = unsafe { (lib.sd_bus_message_get_member)(sig.0) };
            if member_ptr.is_null() {
                continue;
            }
            let Ok(member) = unsafe { CStr::from_ptr(member_ptr) }.to_str() else {
                continue;
            };
            match member {
                "SecretInfoQuery" => {
                    if answered || !is_screen_locked() {
                        break;
                    }
                    let Ok(secret_c) = CString::new(credential.as_str())
                        .map(|text| Zeroizing::new(text.into_bytes_with_nul()))
                    else {
                        break;
                    };
                    let mut ans_raw = null_mut();
                    if unsafe {
                        (lib.sd_bus_message_new_method_call)(
                            peer.0,
                            &mut ans_raw,
                            null(),
                            GDM_VERIFIER_PATH_C.as_ptr(),
                            GDM_VERIFIER_IFACE.as_ptr(),
                            c"AnswerQuery".as_ptr(),
                        )
                    } < 0
                    {
                        break;
                    }
                    let ans = MsgGuard(ans_raw, lib);
                    unsafe { (lib.sd_bus_message_sensitive)(ans.0) };
                    if unsafe {
                        (lib.sd_bus_message_append_basic)(
                            ans.0,
                            b's' as c_char,
                            GDM_SERVICE_NAME.as_ptr().cast(),
                        )
                    } < 0
                        || unsafe {
                            (lib.sd_bus_message_append_basic)(
                                ans.0,
                                b's' as c_char,
                                secret_c.as_ptr().cast(),
                            )
                        } < 0
                    {
                        break;
                    }
                    let mut ans_reply = null_mut();
                    if unsafe {
                        (lib.sd_bus_call)(
                            peer.0,
                            ans.0,
                            CALL_TIMEOUT_USEC,
                            null_mut(),
                            &mut ans_reply,
                        )
                    } < 0
                    {
                        break;
                    }
                    if !ans_reply.is_null() {
                        drop(MsgGuard(ans_reply, lib));
                    }
                    answered = true;
                }
                "VerificationComplete" => {
                    if !answered {
                        break;
                    }
                    let unlock_deadline = Instant::now() + Duration::from_secs(5);
                    let mut activated = false;
                    let mut retried = false;
                    let start = Instant::now();
                    while Instant::now() < unlock_deadline {
                        if !is_screen_locked() {
                            return true;
                        }
                        if !activated && start.elapsed() >= Duration::from_millis(400) {
                            activated = true;
                            let _ = run_short_command(
                                "loginctl",
                                &["activate", "--", session_id],
                                Duration::from_secs(1),
                            );
                        } else if activated
                            && !retried
                            && start.elapsed() >= Duration::from_millis(1000)
                        {
                            retried = true;
                            let _ = run_short_command(
                                "loginctl",
                                &["unlock-session", "--", session_id],
                                Duration::from_secs(1),
                            );
                            let _ = run_short_command(
                                "gdbus",
                                &[
                                    "call",
                                    "--session",
                                    "--dest",
                                    "org.gnome.ScreenSaver",
                                    "--object-path",
                                    "/org/gnome/ScreenSaver",
                                    "--method",
                                    "org.gnome.ScreenSaver.SetActive",
                                    "false",
                                ],
                                Duration::from_secs(1),
                            );
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    return true;
                }
                "VerificationFailed" => {
                    eprintln!(
                        "[piulink-linux-host] GDM UserVerifier rejected unlock password (session={session_id})"
                    );
                    return true;
                }
                "InfoQuery" | "ServiceUnavailable" | "ConversationStopped" => break,
                _ => {}
            }
        }
        false
    }
}
