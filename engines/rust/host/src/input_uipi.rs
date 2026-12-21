//! Windows UIPI (User Interface Privilege Isolation) active dual-path probe and
//! rate-limited diagnostic reporting.
//!
//! On the default desktop (`winsta0\default`), when a non-elevated (Low/Medium)
//! host calls `SendInput` while the cursor or foreground focus is on an elevated
//! (High/System) or `uiAccess=true` window, Windows either returns `0` or
//! silently drops the input while still returning `sent > 0`.
//!
//! Performance and safety guarantees:
//! - Current process integrity level and `uiAccess` flag are queried once via `OnceLock`.
//!   When already running as `SYSTEM` or with `uiAccess=true`, probing is a zero-syscall fast path.
//! - Target PID probe results are cached for 5 seconds (500ms for transient `Unavailable`
//!   results) in a bounded 64-entry map so high-rate pointer events avoid per-event kernel overhead.
//! - All Win32 process/token handles are wrapped in an RAII `OwnedHandle` guard.

#![allow(dead_code)]

use std::{
    collections::HashMap,
    ffi::c_void,
    mem::size_of,
    ptr,
    sync::OnceLock,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GetLastError, HANDLE, HWND, POINT},
    System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    },
    UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId,
        WindowFromPoint,
    },
};

/// Windows Mandatory Integrity Level RID constants (from `winnt.h`).
pub const SECURITY_MANDATORY_UNTRUSTED_RID: u32 = 0x0000;
pub const SECURITY_MANDATORY_LOW_RID: u32 = 0x1000;
pub const SECURITY_MANDATORY_MEDIUM_RID: u32 = 0x2000;
pub const SECURITY_MANDATORY_HIGH_RID: u32 = 0x3000;
pub const SECURITY_MANDATORY_SYSTEM_RID: u32 = 0x4000;

const TOKEN_QUERY_ACCESS: u32 = 0x0008;
const TOKEN_INTEGRITY_LEVEL_CLASS: u32 = 25;
const TOKEN_UI_ACCESS_CLASS: u32 = 26;

pub const PID_PRIVILEGE_CACHE_TTL: Duration = Duration::from_secs(5);
pub const UNAVAILABLE_PRIVILEGE_CACHE_TTL: Duration = Duration::from_millis(500);
pub const MAX_PID_PRIVILEGE_CACHE_ENTRIES: usize = 64;
pub const DEFAULT_DIAGNOSTIC_REPORT_INTERVAL: Duration = Duration::from_secs(5);

/// UIPI-relevant token attributes of a Windows process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WinProcessPrivilege {
    pub integrity_rid: u32,
    pub ui_access: bool,
}

/// Result of probing a target window's owning process token.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TargetPrivilegeProbe {
    /// Successfully queried target process integrity RID and `uiAccess`.
    Resolved(WinProcessPrivilege),
    /// Opening the target process or token with minimal read-only access failed
    /// with `ERROR_ACCESS_DENIED`, indicating a higher-privilege or PPL process.
    AccessDenied,
    /// Target window was null, exited, or otherwise unavailable; do not false-positive.
    Unavailable,
}

/// Which probe path detected the UIPI-blocking window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UipiBlockSource {
    CursorWindow,
    ForegroundWindow,
}

impl UipiBlockSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CursorWindow => "cursor",
            Self::ForegroundWindow => "foreground",
        }
    }
}

/// Details about a detected UIPI block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UipiBlockInfo {
    pub source: UipiBlockSource,
    pub target_pid: u32,
    pub target_probe: TargetPrivilegeProbe,
}

impl UipiBlockInfo {
    pub fn format_diagnostic(&self, blocked_count: u64) -> String {
        self.format_diagnostic_with_broker(blocked_count, false)
    }

    pub fn format_diagnostic_with_broker(&self, blocked_count: u64, broker_configured: bool) -> String {
        let target_desc = match self.target_probe {
            TargetPrivilegeProbe::Resolved(priv_info) => {
                if priv_info.ui_access {
                    format!(
                        "{} (0x{:04x}, uiAccess=true)",
                        integrity_level_name(priv_info.integrity_rid),
                        priv_info.integrity_rid
                    )
                } else {
                    format!(
                        "{} (0x{:04x})",
                        integrity_level_name(priv_info.integrity_rid),
                        priv_info.integrity_rid
                    )
                }
            }
            TargetPrivilegeProbe::AccessDenied => "elevated/protected (access denied)".to_owned(),
            TargetPrivilegeProbe::Unavailable => "unavailable".to_owned(),
        };
        if broker_configured {
            format!(
                "Input: routing input via SYSTEM broker for elevated {} window (pid={}, integrity={}, uipi_routed_count={})",
                self.source.as_str(),
                self.target_pid,
                target_desc,
                blocked_count
            )
        } else {
            format!(
                "Input: UIPI blocked input to elevated {} window (pid={}, integrity={}); run PiuLink Host as a Windows service (SYSTEM) or elevated process to control elevated windows (uipi_blocked_count={})",
                self.source.as_str(),
                self.target_pid,
                target_desc,
                blocked_count
            )
        }
    }
}

/// Human-readable name for a Windows mandatory integrity level RID.
pub const fn integrity_level_name(rid: u32) -> &'static str {
    if rid >= SECURITY_MANDATORY_SYSTEM_RID {
        "System"
    } else if rid >= SECURITY_MANDATORY_HIGH_RID {
        "High"
    } else if rid >= SECURITY_MANDATORY_MEDIUM_RID {
        "Medium"
    } else if rid >= SECURITY_MANDATORY_LOW_RID {
        "Low"
    } else {
        "Untrusted"
    }
}

/// Pure predicate determining whether injecting input from `self_priv` to `target`
/// will be blocked by Windows UIPI on the default desktop.
pub const fn is_uipi_target_blocked(
    self_priv: WinProcessPrivilege,
    target: TargetPrivilegeProbe,
) -> bool {
    if self_priv.integrity_rid >= SECURITY_MANDATORY_SYSTEM_RID || self_priv.ui_access {
        return false;
    }
    match target {
        TargetPrivilegeProbe::Unavailable => false,
        TargetPrivilegeProbe::AccessDenied => true,
        TargetPrivilegeProbe::Resolved(t) => {
            t.integrity_rid > self_priv.integrity_rid
                || (t.integrity_rid == self_priv.integrity_rid
                    && t.ui_access
                    && !self_priv.ui_access)
        }
    }
}

/// Pure predicate for dual-path UIPI checking (window under cursor + foreground window).
pub const fn is_dual_uipi_blocked(
    self_priv: WinProcessPrivilege,
    point_target: TargetPrivilegeProbe,
    foreground_target: TargetPrivilegeProbe,
) -> bool {
    is_uipi_target_blocked(self_priv, point_target)
        || is_uipi_target_blocked(self_priv, foreground_target)
}

#[derive(Clone, Copy, Debug)]
struct CachedPidEntry {
    probe: TargetPrivilegeProbe,
    blocked: bool,
    expires_at: Instant,
}

/// Dual-path Windows UIPI target probe with bounded 5-second PID cache.
#[derive(Default)]
pub struct UipiTargetProbe {
    pid_cache: HashMap<u32, CachedPidEntry>,
}

impl UipiTargetProbe {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn cache_len(&self) -> usize {
        self.pid_cache.len()
    }

    /// Probes both the window at `(screen_x, screen_y)` and the current foreground window.
    /// Zero Win32 syscalls when the current process runs as `SYSTEM` or `uiAccess=true`.
    pub fn check_point(&mut self, screen_x: i32, screen_y: i32) -> Option<UipiBlockInfo> {
        let (self_pid, self_priv) = current_process_privilege()?;
        if self_priv.integrity_rid >= SECURITY_MANDATORY_SYSTEM_RID || self_priv.ui_access {
            return None;
        }
        // SAFETY: `WindowFromPoint` and `GetAncestor` are read-only user32 queries.
        let hwnd = unsafe {
            let raw = WindowFromPoint(POINT {
                x: screen_x,
                y: screen_y,
            });
            if raw.0.is_null() {
                HWND::default()
            } else {
                let root = GetAncestor(raw, GA_ROOT);
                if root.0.is_null() { raw } else { root }
            }
        };
        let point_pid = hwnd_to_pid(hwnd);
        let fg_pid = hwnd_to_pid(unsafe { GetForegroundWindow() });
        self.check_dual_pids_at(
            Instant::now(),
            self_pid,
            self_priv,
            point_pid,
            fg_pid,
            probe_process_privilege,
        )
    }

    /// Probes both the window under the current physical cursor and the foreground window.
    /// Falls back to foreground-only if `GetCursorPos` fails.
    pub fn check_cursor_point(&mut self) -> Option<UipiBlockInfo> {
        let (_, self_priv) = current_process_privilege()?;
        if self_priv.integrity_rid >= SECURITY_MANDATORY_SYSTEM_RID || self_priv.ui_access {
            return None;
        }
        let mut pt = POINT::default();
        // SAFETY: `GetCursorPos` writes to a valid stack `POINT`.
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            self.check_point(pt.x, pt.y)
        } else {
            self.check_foreground()
        }
    }

    /// Probes only the current foreground window.
    pub fn check_foreground(&mut self) -> Option<UipiBlockInfo> {
        let (self_pid, self_priv) = current_process_privilege()?;
        if self_priv.integrity_rid >= SECURITY_MANDATORY_SYSTEM_RID || self_priv.ui_access {
            return None;
        }
        let fg_pid = hwnd_to_pid(unsafe { GetForegroundWindow() });
        self.check_dual_pids_at(
            Instant::now(),
            self_pid,
            self_priv,
            None,
            fg_pid,
            probe_process_privilege,
        )
    }

    /// Dual-path PID check with injectable clock and probe function for deterministic testing.
    pub fn check_dual_pids_at<F>(
        &mut self,
        now: Instant,
        self_pid: u32,
        self_priv: WinProcessPrivilege,
        point_pid: Option<u32>,
        foreground_pid: Option<u32>,
        mut probe_fn: F,
    ) -> Option<UipiBlockInfo>
    where
        F: FnMut(u32) -> TargetPrivilegeProbe,
    {
        if self_priv.integrity_rid >= SECURITY_MANDATORY_SYSTEM_RID || self_priv.ui_access {
            return None;
        }
        if let Some(pid) = point_pid {
            if let Some(info) = self.check_pid_at(
                now,
                pid,
                self_pid,
                self_priv,
                UipiBlockSource::CursorWindow,
                &mut probe_fn,
            ) {
                return Some(info);
            }
        }
        if let Some(fg_pid) = foreground_pid {
            if let Some(info) = self.check_pid_at(
                now,
                fg_pid,
                self_pid,
                self_priv,
                UipiBlockSource::ForegroundWindow,
                &mut probe_fn,
            ) {
                return Some(info);
            }
        }
        None
    }

    fn check_pid_at<F>(
        &mut self,
        now: Instant,
        target_pid: u32,
        self_pid: u32,
        self_priv: WinProcessPrivilege,
        source: UipiBlockSource,
        mut probe_fn: F,
    ) -> Option<UipiBlockInfo>
    where
        F: FnMut(u32) -> TargetPrivilegeProbe,
    {
        if target_pid == 0 || target_pid == self_pid {
            return None;
        }

        if let Some(&entry) = self.pid_cache.get(&target_pid) {
            if now < entry.expires_at {
                return entry.blocked.then_some(UipiBlockInfo {
                    source,
                    target_pid,
                    target_probe: entry.probe,
                });
            }
        }

        let probe = probe_fn(target_pid);
        let blocked = is_uipi_target_blocked(self_priv, probe);
        let ttl = if matches!(probe, TargetPrivilegeProbe::Unavailable) {
            UNAVAILABLE_PRIVILEGE_CACHE_TTL
        } else {
            PID_PRIVILEGE_CACHE_TTL
        };

        if self.pid_cache.len() >= MAX_PID_PRIVILEGE_CACHE_ENTRIES {
            self.pid_cache.retain(|_, entry| now < entry.expires_at);
            if self.pid_cache.len() >= MAX_PID_PRIVILEGE_CACHE_ENTRIES {
                self.pid_cache.clear();
            }
        }

        self.pid_cache.insert(
            target_pid,
            CachedPidEntry {
                probe,
                blocked,
                expires_at: now + ttl,
            },
        );

        blocked.then_some(UipiBlockInfo {
            source,
            target_pid,
            target_probe: probe,
        })
    }
}

/// Snapshot of UIPI diagnostic state for inspection/reporting.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UipiDiagnosticStatus {
    pub uipi_blocked: bool,
    pub blocked_count: u64,
    pub last_block: Option<UipiBlockInfo>,
}

/// Tracks UIPI-blocked input state/counter and rate-limits diagnostic messages.
pub struct UipiDiagnosticTracker {
    blocked_count: u64,
    currently_blocked: bool,
    last_block: Option<UipiBlockInfo>,
    last_reported: Option<Instant>,
    report_interval: Duration,
}

impl Default for UipiDiagnosticTracker {
    fn default() -> Self {
        Self::with_interval(DEFAULT_DIAGNOSTIC_REPORT_INTERVAL)
    }
}

impl UipiDiagnosticTracker {
    pub fn with_interval(report_interval: Duration) -> Self {
        Self {
            blocked_count: 0,
            currently_blocked: false,
            last_block: None,
            last_reported: None,
            report_interval,
        }
    }

    /// Records a UIPI-blocked event and returns a diagnostic log line if the
    /// rate-limit interval has elapsed.
    pub fn record_blocked(&mut self, now: Instant, info: UipiBlockInfo) -> Option<String> {
        self.record_blocked_with_broker(now, info, false)
    }

    /// Records a UIPI-blocked event with awareness of whether the SYSTEM broker
    /// is available to transparently deliver the input.
    pub fn record_blocked_with_broker(
        &mut self,
        now: Instant,
        info: UipiBlockInfo,
        broker_configured: bool,
    ) -> Option<String> {
        self.blocked_count = self.blocked_count.saturating_add(1);
        self.currently_blocked = true;
        self.last_block = Some(info);
        let should_report = self
            .last_reported
            .map_or(true, |prev| now.saturating_duration_since(prev) >= self.report_interval);
        if should_report {
            self.last_reported = Some(now);
            Some(info.format_diagnostic_with_broker(self.blocked_count, broker_configured))
        } else {
            None
        }
    }

    /// Clears the active `currently_blocked` state while preserving the monotonic counter.
    pub fn record_allowed(&mut self) {
        self.currently_blocked = false;
    }

    pub fn is_blocked(&self) -> bool {
        self.currently_blocked
    }

    pub fn blocked_count(&self) -> u64 {
        self.blocked_count
    }

    pub fn status(&self) -> UipiDiagnosticStatus {
        UipiDiagnosticStatus {
            uipi_blocked: self.currently_blocked,
            blocked_count: self.blocked_count,
            last_block: self.last_block,
        }
    }
}

/// Reads and caches `(pid, WinProcessPrivilege)` for the current host process.
pub fn current_process_privilege() -> Option<(u32, WinProcessPrivilege)> {
    static SELF_PRIV: OnceLock<Option<(u32, WinProcessPrivilege)>> = OnceLock::new();
    *SELF_PRIV.get_or_init(|| {
        // SAFETY: Querying the current process pseudo-handle and PID is always valid.
        let pid = unsafe { GetCurrentProcessId() };
        let proc_handle = unsafe { GetCurrentProcess() };
        match query_token_privilege(proc_handle) {
            TargetPrivilegeProbe::Resolved(priv_info) => Some((pid, priv_info)),
            _ => None,
        }
    })
}

fn hwnd_to_pid(hwnd: HWND) -> Option<u32> {
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: `hwnd` is non-null and `pid` points to a valid stack `u32`.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    (pid != 0).then_some(pid)
}

/// RAII wrapper for Win32 `HANDLE` values that must be closed with `CloseHandle`.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes an owned handle acquired from `OpenProcess` or `OpenProcessToken`.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

#[repr(C)]
struct TokenMandatoryLabel {
    sid: *mut c_void,
    attributes: u32,
}

#[link(name = "advapi32")]
extern "system" {
    fn OpenProcessToken(
        process_handle: *mut c_void,
        desired_access: u32,
        token_handle: *mut *mut c_void,
    ) -> i32;
    fn GetTokenInformation(
        token_handle: *mut c_void,
        token_information_class: u32,
        token_information: *mut c_void,
        token_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
    fn GetSidSubAuthorityCount(p_sid: *mut c_void) -> *mut u8;
    fn GetSidSubAuthority(p_sid: *mut c_void, n_sub_authority: u32) -> *mut u32;
}

fn probe_process_privilege(pid: u32) -> TargetPrivilegeProbe {
    // SAFETY: Minimal read-only handle wrapped in `OwnedHandle`.
    let proc_handle = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(h) => OwnedHandle(h),
        Err(err) => {
            return if err.code() == ERROR_ACCESS_DENIED.to_hresult() {
                TargetPrivilegeProbe::AccessDenied
            } else {
                TargetPrivilegeProbe::Unavailable
            };
        }
    };
    query_token_privilege(proc_handle.0)
}

fn query_token_privilege(process_handle: HANDLE) -> TargetPrivilegeProbe {
    let mut raw_token: *mut c_void = ptr::null_mut();
    // SAFETY: `process_handle` is valid; `raw_token` is wrapped in `OwnedHandle` on success.
    let opened = unsafe { OpenProcessToken(process_handle.0, TOKEN_QUERY_ACCESS, &mut raw_token) };
    if opened == 0 {
        let last_err = unsafe { GetLastError() };
        return if last_err == ERROR_ACCESS_DENIED {
            TargetPrivilegeProbe::AccessDenied
        } else {
            TargetPrivilegeProbe::Unavailable
        };
    }
    if raw_token.is_null() {
        return TargetPrivilegeProbe::Unavailable;
    }
    let token = OwnedHandle(HANDLE(raw_token));

    // Zero-allocation 256-byte stack fast path with 8-byte alignment for `TOKEN_MANDATORY_LABEL`.
    let mut stack_buf = [0u64; 32];
    let mut heap_buf: Vec<u64> = Vec::new();
    let mut ret_len = 0u32;
    // SAFETY: Buffer pointer and byte length match `stack_buf`.
    let mut ok = unsafe {
        GetTokenInformation(
            token.0.0,
            TOKEN_INTEGRITY_LEVEL_CLASS,
            stack_buf.as_mut_ptr().cast::<c_void>(),
            (stack_buf.len() * size_of::<u64>()) as u32,
            &mut ret_len,
        )
    };
    let label_ptr = if ok != 0 {
        stack_buf.as_ptr()
    } else if ret_len as usize > stack_buf.len() * size_of::<u64>() {
        heap_buf.resize((ret_len as usize).div_ceil(size_of::<u64>()), 0);
        ok = unsafe {
            GetTokenInformation(
                token.0.0,
                TOKEN_INTEGRITY_LEVEL_CLASS,
                heap_buf.as_mut_ptr().cast::<c_void>(),
                (heap_buf.len() * size_of::<u64>()) as u32,
                &mut ret_len,
            )
        };
        heap_buf.as_ptr()
    } else {
        stack_buf.as_ptr()
    };
    if ok == 0 {
        return TargetPrivilegeProbe::Unavailable;
    }

    // SAFETY: `GetTokenInformation(TokenIntegrityLevel)` succeeded and populated `TokenMandatoryLabel`.
    let integrity_rid = unsafe {
        let label = &*label_ptr.cast::<TokenMandatoryLabel>();
        if label.sid.is_null() {
            return TargetPrivilegeProbe::Unavailable;
        }
        let count_ptr = GetSidSubAuthorityCount(label.sid);
        if count_ptr.is_null() || *count_ptr == 0 {
            return TargetPrivilegeProbe::Unavailable;
        }
        let rid_ptr = GetSidSubAuthority(label.sid, u32::from(*count_ptr - 1));
        if rid_ptr.is_null() {
            return TargetPrivilegeProbe::Unavailable;
        }
        *rid_ptr
    };

    let mut ui_access_raw = 0u32;
    let mut ui_ret_len = 0u32;
    // SAFETY: `TokenUIAccess` writes a single `DWORD (u32)`.
    let ui_ok = unsafe {
        GetTokenInformation(
            token.0.0,
            TOKEN_UI_ACCESS_CLASS,
            (&mut ui_access_raw as *mut u32).cast::<c_void>(),
            size_of::<u32>() as u32,
            &mut ui_ret_len,
        )
    };
    let ui_access = ui_ok != 0 && ui_access_raw != 0;

    TargetPrivilegeProbe::Resolved(WinProcessPrivilege {
        integrity_rid,
        ui_access,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOW: WinProcessPrivilege = WinProcessPrivilege {
        integrity_rid: SECURITY_MANDATORY_LOW_RID,
        ui_access: false,
    };
    const MEDIUM: WinProcessPrivilege = WinProcessPrivilege {
        integrity_rid: SECURITY_MANDATORY_MEDIUM_RID,
        ui_access: false,
    };
    const MEDIUM_UI_ACCESS: WinProcessPrivilege = WinProcessPrivilege {
        integrity_rid: SECURITY_MANDATORY_MEDIUM_RID,
        ui_access: true,
    };
    const HIGH: WinProcessPrivilege = WinProcessPrivilege {
        integrity_rid: SECURITY_MANDATORY_HIGH_RID,
        ui_access: false,
    };
    const SYSTEM: WinProcessPrivilege = WinProcessPrivilege {
        integrity_rid: SECURITY_MANDATORY_SYSTEM_RID,
        ui_access: false,
    };

    #[test]
    fn integrity_comparison_rules() {
        // Medium host vs lower/equal/higher targets
        assert!(!is_uipi_target_blocked(MEDIUM, TargetPrivilegeProbe::Resolved(LOW)));
        assert!(!is_uipi_target_blocked(MEDIUM, TargetPrivilegeProbe::Resolved(MEDIUM)));
        assert!(is_uipi_target_blocked(MEDIUM, TargetPrivilegeProbe::Resolved(MEDIUM_UI_ACCESS)));
        assert!(is_uipi_target_blocked(MEDIUM, TargetPrivilegeProbe::Resolved(HIGH)));
        assert!(is_uipi_target_blocked(MEDIUM, TargetPrivilegeProbe::Resolved(SYSTEM)));
        assert!(is_uipi_target_blocked(MEDIUM, TargetPrivilegeProbe::AccessDenied));
        assert!(!is_uipi_target_blocked(MEDIUM, TargetPrivilegeProbe::Unavailable));

        // High host vs Medium/High/System
        assert!(!is_uipi_target_blocked(HIGH, TargetPrivilegeProbe::Resolved(MEDIUM)));
        assert!(!is_uipi_target_blocked(HIGH, TargetPrivilegeProbe::Resolved(HIGH)));
        assert!(is_uipi_target_blocked(HIGH, TargetPrivilegeProbe::Resolved(SYSTEM)));
        assert!(is_uipi_target_blocked(HIGH, TargetPrivilegeProbe::AccessDenied));

        // SYSTEM and uiAccess=true hosts are never blocked on default desktop
        assert!(!is_uipi_target_blocked(SYSTEM, TargetPrivilegeProbe::Resolved(HIGH)));
        assert!(!is_uipi_target_blocked(SYSTEM, TargetPrivilegeProbe::Resolved(SYSTEM)));
        assert!(!is_uipi_target_blocked(SYSTEM, TargetPrivilegeProbe::AccessDenied));
        assert!(!is_uipi_target_blocked(
            MEDIUM_UI_ACCESS,
            TargetPrivilegeProbe::Resolved(HIGH)
        ));
        assert!(!is_uipi_target_blocked(
            MEDIUM_UI_ACCESS,
            TargetPrivilegeProbe::AccessDenied
        ));
    }

    #[test]
    fn dual_path_blocks_when_either_cursor_or_foreground_is_elevated() {
        assert!(!is_dual_uipi_blocked(
            MEDIUM,
            TargetPrivilegeProbe::Resolved(MEDIUM),
            TargetPrivilegeProbe::Resolved(MEDIUM),
        ));
        assert!(is_dual_uipi_blocked(
            MEDIUM,
            TargetPrivilegeProbe::Resolved(HIGH),
            TargetPrivilegeProbe::Resolved(MEDIUM),
        ));
        assert!(is_dual_uipi_blocked(
            MEDIUM,
            TargetPrivilegeProbe::Resolved(MEDIUM),
            TargetPrivilegeProbe::Resolved(HIGH),
        ));

        let mut probe = UipiTargetProbe::new();
        let now = Instant::now();

        // Cursor over normal desktop (pid 200), foreground is elevated Task Manager (pid 300)
        let res = probe.check_dual_pids_at(now, 100, MEDIUM, Some(200), Some(300), |pid| match pid {
            200 => TargetPrivilegeProbe::Resolved(MEDIUM),
            300 => TargetPrivilegeProbe::Resolved(HIGH),
            _ => TargetPrivilegeProbe::Unavailable,
        });
        assert_eq!(
            res,
            Some(UipiBlockInfo {
                source: UipiBlockSource::ForegroundWindow,
                target_pid: 300,
                target_probe: TargetPrivilegeProbe::Resolved(HIGH),
            })
        );

        // Cursor over elevated window (pid 300), foreground is normal window (pid 200)
        let res = probe.check_dual_pids_at(now, 100, MEDIUM, Some(300), Some(200), |_| {
            panic!("both PIDs should be served from 5-second cache")
        });
        assert_eq!(
            res,
            Some(UipiBlockInfo {
                source: UipiBlockSource::CursorWindow,
                target_pid: 300,
                target_probe: TargetPrivilegeProbe::Resolved(HIGH),
            })
        );
    }

    #[test]
    fn system_and_ui_access_hosts_bypass_probes_with_zero_calls() {
        let mut probe = UipiTargetProbe::new();
        let now = Instant::now();
        let mut calls = 0usize;

        for host_priv in [SYSTEM, MEDIUM_UI_ACCESS] {
            let res = probe.check_dual_pids_at(now, 100, host_priv, Some(200), Some(300), |_| {
                calls += 1;
                TargetPrivilegeProbe::AccessDenied
            });
            assert_eq!(res, None);
        }
        assert_eq!(calls, 0);

        // Self PID and PID 0 also skip probing
        let res = probe.check_dual_pids_at(now, 100, MEDIUM, Some(0), Some(100), |_| {
            calls += 1;
            TargetPrivilegeProbe::AccessDenied
        });
        assert_eq!(res, None);
        assert_eq!(calls, 0);
    }

    #[test]
    fn pid_cache_hits_for_5s_and_reprobes_on_expiry() {
        let mut probe = UipiTargetProbe::new();
        let t0 = Instant::now();
        let mut calls = 0usize;

        // First probe at t0 -> High (blocked)
        let first = probe.check_dual_pids_at(t0, 100, MEDIUM, Some(500), None, |_| {
            calls += 1;
            TargetPrivilegeProbe::Resolved(HIGH)
        });
        assert!(first.is_some());
        assert_eq!(calls, 1);

        // Within 5s (t0 + 4999ms) -> cache hit, no re-probe
        let cached = probe.check_dual_pids_at(
            t0 + Duration::from_millis(4999),
            100,
            MEDIUM,
            Some(500),
            None,
            |_| {
                calls += 1;
                TargetPrivilegeProbe::Resolved(MEDIUM)
            },
        );
        assert!(cached.is_some());
        assert_eq!(calls, 1);

        // At t0 + 5s -> cache expired, re-probes and sees Medium (allowed)
        let after_expiry = probe.check_dual_pids_at(
            t0 + PID_PRIVILEGE_CACHE_TTL,
            100,
            MEDIUM,
            Some(500),
            None,
            |_| {
                calls += 1;
                TargetPrivilegeProbe::Resolved(MEDIUM)
            },
        );
        assert!(after_expiry.is_none());
        assert_eq!(calls, 2);
    }

    #[test]
    fn unavailable_probe_expires_after_500ms() {
        let mut probe = UipiTargetProbe::new();
        let t0 = Instant::now();
        let mut calls = 0usize;

        assert!(probe
            .check_dual_pids_at(t0, 100, MEDIUM, Some(600), None, |_| {
                calls += 1;
                TargetPrivilegeProbe::Unavailable
            })
            .is_none());
        assert_eq!(calls, 1);

        // Cached at 499ms
        assert!(probe
            .check_dual_pids_at(
                t0 + Duration::from_millis(499),
                100,
                MEDIUM,
                Some(600),
                None,
                |_| {
                    calls += 1;
                    TargetPrivilegeProbe::AccessDenied
                }
            )
            .is_none());
        assert_eq!(calls, 1);

        // Expired at 500ms -> now sees AccessDenied
        let blocked = probe.check_dual_pids_at(
            t0 + UNAVAILABLE_PRIVILEGE_CACHE_TTL,
            100,
            MEDIUM,
            Some(600),
            None,
            |_| {
                calls += 1;
                TargetPrivilegeProbe::AccessDenied
            },
        );
        assert!(blocked.is_some());
        assert_eq!(calls, 2);
    }

    #[test]
    fn pid_cache_stays_bounded_at_max_entries() {
        let mut probe = UipiTargetProbe::new();
        let t0 = Instant::now();

        for pid in 1000..(1000 + MAX_PID_PRIVILEGE_CACHE_ENTRIES as u32 + 20) {
            let _ = probe.check_dual_pids_at(t0, 1, MEDIUM, Some(pid), None, |_| {
                TargetPrivilegeProbe::Resolved(MEDIUM)
            });
            assert!(probe.cache_len() <= MAX_PID_PRIVILEGE_CACHE_ENTRIES);
        }
    }

    #[test]
    fn rate_limited_diagnostic_reporting_tracks_count_and_throttles_logs() {
        let mut tracker = UipiDiagnosticTracker::with_interval(Duration::from_secs(5));
        let t0 = Instant::now();
        let block = UipiBlockInfo {
            source: UipiBlockSource::ForegroundWindow,
            target_pid: 4242,
            target_probe: TargetPrivilegeProbe::Resolved(HIGH),
        };

        assert!(!tracker.is_blocked());
        assert_eq!(tracker.blocked_count(), 0);

        // First block emits a clear diagnostic message
        let msg1 = tracker
            .record_blocked(t0, block)
            .expect("first UIPI block must emit diagnostic");
        assert!(msg1.contains("UIPI blocked input"));
        assert!(msg1.contains("foreground"));
        assert!(msg1.contains("pid=4242"));
        assert!(msg1.contains("High"));
        assert!(msg1.contains("uipi_blocked_count=1"));
        assert!(tracker.is_blocked());
        assert_eq!(tracker.blocked_count(), 1);

        // Second block within 5s increments count but is rate-limited
        assert!(tracker
            .record_blocked(t0 + Duration::from_secs(2), block)
            .is_none());
        assert_eq!(tracker.blocked_count(), 2);
        assert!(tracker.is_blocked());

        // Block at t0 + 5s emits again with updated count
        let msg2 = tracker
            .record_blocked(t0 + Duration::from_secs(5), block)
            .expect("diagnostic should emit again after rate-limit interval");
        assert!(msg2.contains("uipi_blocked_count=3"));
        assert_eq!(tracker.status().blocked_count, 3);
        assert_eq!(tracker.status().last_block, Some(block));

        // Allowed clears active blocked flag but retains monotonic counter
        tracker.record_allowed();
        assert!(!tracker.is_blocked());
        assert_eq!(tracker.blocked_count(), 3);
    }

    #[test]
    fn current_process_privilege_resolves_live_token() {
        let (pid, priv_info) =
            current_process_privilege().expect("current Windows process token should be queryable");
        assert_ne!(pid, 0);
        assert!(priv_info.integrity_rid >= SECURITY_MANDATORY_LOW_RID);
    }
}
