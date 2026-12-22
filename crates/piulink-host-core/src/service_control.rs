//! Pure-Rust Windows Service Control Manager (SCM) & Session Guardian.
//!
//! Uses direct `advapi32` calls (`OpenSCManagerW`, `OpenServiceW`, `QueryServiceStatusEx`,
//! `StartServiceW`, `ControlService`).

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

pub const RUST_STREAM_SERVICE_NAME: &str = "PiuLinkRustStream";
pub const LEGACY_SUNSHINE_SERVICE_NAME: &str = "SunshineService";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ServiceRunState {
    NotInstalled,
    Stopped,
    StartPending,
    StopPending,
    Running,
    AccessDenied,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatusSnapshot {
    pub service_name: String,
    pub installed: bool,
    pub state: ServiceRunState,
    pub pid: Option<u32>,
}

/// Queries the current status of a Windows service by name without shelling out.
pub fn query_service_status(service_name: &str) -> ServiceStatusSnapshot {
    #[cfg(windows)]
    {
        query_windows_service_status(service_name)
    }
    #[cfg(not(windows))]
    {
        ServiceStatusSnapshot {
            service_name: service_name.to_string(),
            installed: false,
            state: ServiceRunState::NotInstalled,
            pid: None,
        }
    }
}

/// Starts a Windows service if installed and currently stopped.
pub fn start_service(service_name: &str) -> Result<ServiceStatusSnapshot> {
    #[cfg(windows)]
    {
        start_windows_service(service_name)
    }
    #[cfg(not(windows))]
    {
        bail!("Service control requires Windows: {service_name}");
    }
}

/// Stops a Windows service if installed and running.
pub fn stop_service(service_name: &str) -> Result<ServiceStatusSnapshot> {
    #[cfg(windows)]
    {
        stop_windows_service(service_name)
    }
    #[cfg(not(windows))]
    {
        bail!("Service control requires Windows: {service_name}");
    }
}

/// Configures Windows SCM failure recovery actions (restart after 5s / 15s / 30s,
/// reset counter after 24h, also trigger on non-crash error exits).
pub fn ensure_failure_recovery(service_name: &str) -> Result<()> {
    #[cfg(windows)]
    {
        ensure_windows_failure_recovery(service_name)
    }
    #[cfg(not(windows))]
    {
        let _ = service_name;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ServiceStartType {
    Auto,
    Demand,
    Disabled,
    Unknown,
}

/// Queries the SCM start type (`AUTO_START` / `DEMAND_START` / `DISABLED`) of a Windows service.
pub fn query_service_start_type(service_name: &str) -> ServiceStartType {
    #[cfg(windows)]
    {
        query_windows_service_start_type(service_name)
    }
    #[cfg(not(windows))]
    {
        let _ = service_name;
        ServiceStartType::Unknown
    }
}

/// Sets the SCM start type of a Windows service to `SERVICE_AUTO_START` (`auto = true`)
/// or `SERVICE_DEMAND_START` (`auto = false`). When enabling auto-start, also ensures
/// SCM failure recovery actions are configured.
pub fn set_service_start_type(service_name: &str, auto: bool) -> Result<()> {
    #[cfg(windows)]
    {
        set_windows_service_start_type(service_name, auto)
    }
    #[cfg(not(windows))]
    {
        let _ = (service_name, auto);
        bail!("Service control requires Windows: {service_name}");
    }
}

/// Sets the SCM start type of a Windows service, falling back to an elevated `sc.exe config`
/// prompt if the current process lacks `SERVICE_CHANGE_CONFIG` permission.
pub fn set_service_start_type_with_fallback(service_name: &str, auto: bool) -> Result<()> {
    #[cfg(windows)]
    {
        let snap = query_windows_service_status(service_name);
        if !snap.installed {
            return Ok(());
        }
        let target = if auto {
            ServiceStartType::Auto
        } else {
            ServiceStartType::Demand
        };
        if query_windows_service_start_type(service_name) == target {
            if auto {
                let _ = ensure_windows_failure_recovery(service_name);
            }
            return Ok(());
        }
        if let Err(err) = set_windows_service_start_type(service_name, auto) {
            if is_access_denied_error(&err) {
                let start_arg = if auto { "auto" } else { "demand" };
                run_sc_elevated(&["config", service_name, "start=", start_arg])?;
                if auto {
                    let _ = run_sc_elevated(&[
                        "failure",
                        service_name,
                        "reset=",
                        "86400",
                        "actions=",
                        "restart/5000/restart/15000/restart/30000",
                    ]);
                    let _ = run_sc_elevated(&["failureflag", service_name, "1"]);
                }
            } else {
                return Err(err);
            }
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (service_name, auto);
        bail!("Service control requires Windows: {service_name}");
    }
}

/// Evaluates whether the PiuLink streaming service is healthy or needs attention.
pub fn guardian_check() -> ServiceStatusSnapshot {
    let rust_svc = query_service_status(RUST_STREAM_SERVICE_NAME);
    if rust_svc.installed {
        return rust_svc;
    }
    query_service_status(LEGACY_SUNSHINE_SERVICE_NAME)
}

/// Checks whether a local TCP listener is accepting connections on `127.0.0.1:<port>`.
pub fn is_loopback_port_listening(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(150)).is_ok()
}

/// Starts a Windows service, falling back to an elevated `sc.exe start` prompt if the
/// current process lacks `SERVICE_START` permission, then briefly waits for `Running`
/// (and optionally for `listen_port` to begin listening).
pub fn start_service_with_fallback(
    service_name: &str,
    listen_port: Option<u16>,
) -> Result<ServiceStatusSnapshot> {
    #[cfg(windows)]
    {
        if let Err(err) = start_windows_service(service_name) {
            if is_access_denied_error(&err) {
                run_sc_elevated(&["start", service_name])?;
            } else {
                return Err(err);
            }
        }
        wait_for_service_running(service_name, listen_port, std::time::Duration::from_secs(5));
        Ok(query_windows_service_status(service_name))
    }
    #[cfg(not(windows))]
    {
        let _ = listen_port;
        bail!("Service control requires Windows: {service_name}");
    }
}

/// Stops a Windows service, falling back to elevated `sc.exe stop` if needed,
/// and waits up to 10s for the service to reach `Stopped`.
pub fn stop_service_with_fallback(service_name: &str) -> Result<ServiceStatusSnapshot> {
    #[cfg(windows)]
    {
        if let Err(err) = stop_windows_service(service_name) {
            if is_access_denied_error(&err) {
                run_sc_elevated(&["stop", service_name])?;
            } else {
                return Err(err);
            }
        }
        wait_for_service_stopped(service_name, std::time::Duration::from_secs(10))?;
        Ok(query_windows_service_status(service_name))
    }
    #[cfg(not(windows))]
    {
        bail!("Service control requires Windows: {service_name}");
    }
}

/// Restarts a Windows service (stop -> wait Stopped -> start -> wait Running/port).
pub fn restart_service_with_fallback(
    service_name: &str,
    listen_port: Option<u16>,
) -> Result<ServiceStatusSnapshot> {
    #[cfg(windows)]
    {
        let current = query_windows_service_status(service_name);
        if !current.installed {
            bail!("Service '{service_name}' is not installed.");
        }
        if current.state != ServiceRunState::Stopped {
            if let Err(err) = stop_service_with_fallback(service_name) {
                eprintln!("service_control: stop before restart failed: {err}");
            }
            wait_for_service_stopped(service_name, std::time::Duration::from_secs(10))?;
        }
        start_service_with_fallback(service_name, listen_port)
    }
    #[cfg(not(windows))]
    {
        let _ = listen_port;
        bail!("Service control requires Windows: {service_name}");
    }
}

#[cfg(windows)]
fn is_access_denied_error(err: &anyhow::Error) -> bool {
    let msg = err.to_string().to_ascii_lowercase();
    msg.contains("access denied") || msg.contains("os error 5") || msg.contains("拒绝访问")
}

#[cfg(windows)]
const WIN32_ERROR_ACCESS_DENIED: i32 = 5;
#[cfg(windows)]
const WIN32_ERROR_SERVICE_DOES_NOT_EXIST: i32 = 1060;

#[cfg(windows)]
fn wait_child_with_timeout<T, F, K, W>(
    timeout: std::time::Duration,
    poll_interval: std::time::Duration,
    mut try_wait: F,
    mut kill: K,
    mut wait: W,
    timeout_msg: impl FnOnce() -> String,
) -> Result<T>
where
    F: FnMut() -> std::io::Result<Option<T>>,
    K: FnMut(),
    W: FnMut(),
{
    let started = std::time::Instant::now();
    loop {
        match try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {
                if started.elapsed() > timeout {
                    kill();
                    wait();
                    bail!("{}", timeout_msg());
                }
                std::thread::sleep(poll_interval);
            }
            Err(err) => {
                kill();
                wait();
                return Err(err.into());
            }
        }
    }
}

#[cfg(windows)]
fn snapshot_from_open_service_error(
    service_name: &str,
    raw_os_error: Option<i32>,
) -> ServiceStatusSnapshot {
    match raw_os_error {
        Some(WIN32_ERROR_SERVICE_DOES_NOT_EXIST) => ServiceStatusSnapshot {
            service_name: service_name.to_string(),
            installed: false,
            state: ServiceRunState::NotInstalled,
            pid: None,
        },
        Some(WIN32_ERROR_ACCESS_DENIED) => ServiceStatusSnapshot {
            service_name: service_name.to_string(),
            installed: true,
            state: ServiceRunState::AccessDenied,
            pid: None,
        },
        _ => ServiceStatusSnapshot {
            service_name: service_name.to_string(),
            installed: false,
            state: ServiceRunState::Unknown,
            pid: None,
        },
    }
}

#[cfg(windows)]
fn format_open_service_error(service_name: &str, op: &str, err: &std::io::Error) -> String {
    match err.raw_os_error() {
        Some(WIN32_ERROR_SERVICE_DOES_NOT_EXIST) => {
            format!("Service '{service_name}' is not installed (os error 1060).")
        }
        Some(WIN32_ERROR_ACCESS_DENIED) => {
            format!("OpenServiceW('{service_name}') for {op} access denied (os error 5): {err}")
        }
        _ => format!("OpenServiceW('{service_name}') for {op} failed: {err}"),
    }
}

#[cfg(windows)]
fn run_sc_elevated(args: &[&str]) -> Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let arg_list = args
        .iter()
        .map(|arg| format!("'{}'", arg.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(",");
    let ps_cmd = format!(
        "$p = Start-Process -FilePath 'sc.exe' -ArgumentList @({arg_list}) -Verb RunAs -WindowStyle Hidden -Wait -PassThru; exit $p.ExitCode"
    );
    let child = std::cell::RefCell::new(
        std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &ps_cmd,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?,
    );
    // UAC may sit unconfirmed forever; bound the hold on the caller's lock.
    let status = wait_child_with_timeout(
        std::time::Duration::from_secs(120),
        std::time::Duration::from_millis(100),
        || child.borrow_mut().try_wait(),
        || {
            let _ = child.borrow_mut().kill();
        },
        || {
            let _ = child.borrow_mut().wait();
        },
        || format!("Elevated sc.exe {:?} timed out after 120s (UAC not confirmed).", args),
    )?;
    if !status.success() {
        bail!(
            "Elevated sc.exe {:?} failed (exit={:?}).",
            args,
            status.code()
        );
    }
    Ok(())
}

#[cfg(windows)]
fn wait_for_service_stopped(service_name: &str, timeout: std::time::Duration) -> Result<()> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let snap = query_windows_service_status(service_name);
        if matches!(
            snap.state,
            ServiceRunState::Stopped | ServiceRunState::NotInstalled
        ) {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            bail!("Timed out waiting for service '{service_name}' to stop.");
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
}

#[cfg(windows)]
fn wait_for_service_running(
    service_name: &str,
    listen_port: Option<u16>,
    timeout: std::time::Duration,
) {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let snap = query_windows_service_status(service_name);
        if snap.state == ServiceRunState::Running {
            match listen_port {
                Some(port) if is_loopback_port_listening(port) => return,
                None => return,
                _ => {}
            }
        }
        if std::time::Instant::now() >= deadline {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(180));
    }
}

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn map_state(dw_state: u32) -> ServiceRunState {
    use windows_sys::Win32::System::Services::{
        SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STOPPED, SERVICE_STOP_PENDING,
    };
    match dw_state {
        SERVICE_STOPPED => ServiceRunState::Stopped,
        SERVICE_START_PENDING => ServiceRunState::StartPending,
        SERVICE_STOP_PENDING => ServiceRunState::StopPending,
        SERVICE_RUNNING => ServiceRunState::Running,
        _ => ServiceRunState::Unknown,
    }
}

#[cfg(windows)]
fn query_windows_service_status(service_name: &str) -> ServiceStatusSnapshot {
    use std::mem::size_of;
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx,
        SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_QUERY_STATUS, SERVICE_STATUS_PROCESS,
    };

    let svc_wide = to_wide_null(service_name);
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return ServiceStatusSnapshot {
                service_name: service_name.to_string(),
                installed: false,
                state: ServiceRunState::Unknown,
                pid: None,
            };
        }
        let svc = OpenServiceW(scm, svc_wide.as_ptr(), SERVICE_QUERY_STATUS);
        if svc.is_null() {
            let err = std::io::Error::last_os_error();
            CloseServiceHandle(scm);
            return snapshot_from_open_service_error(service_name, err.raw_os_error());
        }

        let mut ssp: SERVICE_STATUS_PROCESS = std::mem::zeroed();
        let mut needed: u32 = 0;
        let ok = QueryServiceStatusEx(
            svc,
            SC_STATUS_PROCESS_INFO,
            &mut ssp as *mut _ as *mut u8,
            size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut needed,
        );
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);

        if ok == 0 {
            return ServiceStatusSnapshot {
                service_name: service_name.to_string(),
                installed: true,
                state: ServiceRunState::Unknown,
                pid: None,
            };
        }

        ServiceStatusSnapshot {
            service_name: service_name.to_string(),
            installed: true,
            state: map_state(ssp.dwCurrentState),
            pid: if ssp.dwProcessId > 0 {
                Some(ssp.dwProcessId)
            } else {
                None
            },
        }
    }
}

#[cfg(windows)]
fn query_windows_service_start_type(service_name: &str) -> ServiceStartType {
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceConfigW,
        QUERY_SERVICE_CONFIGW, SC_MANAGER_CONNECT, SERVICE_AUTO_START, SERVICE_BOOT_START,
        SERVICE_DEMAND_START, SERVICE_DISABLED, SERVICE_QUERY_CONFIG, SERVICE_SYSTEM_START,
    };

    let svc_wide = to_wide_null(service_name);
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return ServiceStartType::Unknown;
        }
        let svc = OpenServiceW(scm, svc_wide.as_ptr(), SERVICE_QUERY_CONFIG);
        if svc.is_null() {
            CloseServiceHandle(scm);
            return ServiceStartType::Unknown;
        }
        let mut needed: u32 = 0;
        let _ = QueryServiceConfigW(svc, std::ptr::null_mut(), 0, &mut needed);
        if needed == 0 {
            CloseServiceHandle(svc);
            CloseServiceHandle(scm);
            return ServiceStartType::Unknown;
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = QueryServiceConfigW(
            svc,
            buf.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>(),
            needed,
            &mut needed,
        );
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
        if ok == 0 {
            return ServiceStartType::Unknown;
        }
        let cfg = &*(buf.as_ptr().cast::<QUERY_SERVICE_CONFIGW>());
        match cfg.dwStartType {
            SERVICE_AUTO_START | SERVICE_BOOT_START | SERVICE_SYSTEM_START => {
                ServiceStartType::Auto
            }
            SERVICE_DEMAND_START => ServiceStartType::Demand,
            SERVICE_DISABLED => ServiceStartType::Disabled,
            _ => ServiceStartType::Unknown,
        }
    }
}

#[cfg(windows)]
fn set_windows_service_start_type(service_name: &str, auto: bool) -> Result<()> {
    use windows_sys::Win32::System::Services::{
        ChangeServiceConfigW, CloseServiceHandle, OpenSCManagerW, OpenServiceW, SC_MANAGER_CONNECT,
        SERVICE_AUTO_START, SERVICE_CHANGE_CONFIG, SERVICE_DEMAND_START, SERVICE_NO_CHANGE,
    };

    let svc_wide = to_wide_null(service_name);
    let desired = if auto {
        SERVICE_AUTO_START
    } else {
        SERVICE_DEMAND_START
    };
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            bail!("OpenSCManagerW failed.");
        }
        let svc = OpenServiceW(scm, svc_wide.as_ptr(), SERVICE_CHANGE_CONFIG);
        if svc.is_null() {
            let err = std::io::Error::last_os_error();
            CloseServiceHandle(scm);
            bail!("OpenServiceW('{service_name}') for start type failed: {err}");
        }
        let ok = ChangeServiceConfigW(
            svc,
            SERVICE_NO_CHANGE,
            desired,
            SERVICE_NO_CHANGE,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
        );
        let err = if ok == 0 {
            Some(std::io::Error::last_os_error())
        } else {
            None
        };
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
        if let Some(err) = err {
            bail!("ChangeServiceConfigW('{service_name}') failed: {err}");
        }
    }
    if auto {
        let _ = ensure_windows_failure_recovery(service_name);
    }
    Ok(())
}

#[cfg(windows)]
fn ensure_windows_failure_recovery(service_name: &str) -> Result<()> {
    use windows_sys::Win32::System::Services::{
        ChangeServiceConfig2W, CloseServiceHandle, OpenSCManagerW, OpenServiceW,
        SC_ACTION, SC_ACTION_RESTART, SC_MANAGER_CONNECT, SERVICE_CHANGE_CONFIG,
        SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
        SERVICE_FAILURE_ACTIONSW, SERVICE_FAILURE_ACTIONS_FLAG, SERVICE_START,
    };

    let svc_wide = to_wide_null(service_name);
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            bail!("OpenSCManagerW failed.");
        }
        let svc = OpenServiceW(
            scm,
            svc_wide.as_ptr(),
            SERVICE_CHANGE_CONFIG | SERVICE_START,
        );
        if svc.is_null() {
            let err = std::io::Error::last_os_error();
            CloseServiceHandle(scm);
            bail!("OpenServiceW('{service_name}') for failure recovery failed: {err}");
        }

        let mut actions = [
            SC_ACTION {
                Type: SC_ACTION_RESTART,
                Delay: 5_000,
            },
            SC_ACTION {
                Type: SC_ACTION_RESTART,
                Delay: 15_000,
            },
            SC_ACTION {
                Type: SC_ACTION_RESTART,
                Delay: 30_000,
            },
        ];
        let failure_actions = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 86_400,
            lpRebootMsg: std::ptr::null_mut(),
            lpCommand: std::ptr::null_mut(),
            cActions: actions.len() as u32,
            lpsaActions: actions.as_mut_ptr(),
        };
        let ok = ChangeServiceConfig2W(
            svc,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            (&failure_actions as *const SERVICE_FAILURE_ACTIONSW).cast(),
        );
        let first_err = if ok == 0 {
            Some(std::io::Error::last_os_error())
        } else {
            None
        };

        let flag = SERVICE_FAILURE_ACTIONS_FLAG {
            fFailureActionsOnNonCrashFailures: 1,
        };
        let flag_rc = ChangeServiceConfig2W(
            svc,
            SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
            (&flag as *const SERVICE_FAILURE_ACTIONS_FLAG).cast(),
        );
        if flag_rc == 0 {
            eprintln!(
                "ChangeServiceConfig2W('{service_name}') FAILURE_ACTIONS_FLAG failed: {}",
                std::io::Error::last_os_error()
            );
        }

        CloseServiceHandle(svc);
        CloseServiceHandle(scm);

        if let Some(err) = first_err {
            bail!("ChangeServiceConfig2W('{service_name}') failed: {err}");
        }
    }
    Ok(())
}

#[cfg(windows)]
fn start_windows_service(service_name: &str) -> Result<ServiceStatusSnapshot> {
    if let Err(err) = ensure_windows_failure_recovery(service_name) {
        eprintln!("service_control: failure recovery not ensured: {err}");
    }
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, StartServiceW, SC_MANAGER_CONNECT,
        SERVICE_QUERY_STATUS, SERVICE_START,
    };

    let svc_wide = to_wide_null(service_name);
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            bail!("OpenSCManagerW failed.");
        }
        let svc = OpenServiceW(scm, svc_wide.as_ptr(), SERVICE_START | SERVICE_QUERY_STATUS);
        if svc.is_null() {
            let err = std::io::Error::last_os_error();
            CloseServiceHandle(scm);
            bail!("{}", format_open_service_error(service_name, "start", &err));
        }
        let ok = StartServiceW(svc, 0, std::ptr::null());
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            // ERROR_SERVICE_ALREADY_RUNNING (1056) is non-fatal.
            if err.raw_os_error() != Some(1056) {
                bail!("StartServiceW('{service_name}') failed: {err}");
            }
        }
    }
    Ok(query_windows_service_status(service_name))
}

#[cfg(windows)]
fn stop_windows_service(service_name: &str) -> Result<ServiceStatusSnapshot> {
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW, SC_MANAGER_CONNECT,
        SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS, SERVICE_STATUS, SERVICE_STOP,
    };

    let svc_wide = to_wide_null(service_name);
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            bail!("OpenSCManagerW failed.");
        }
        let svc = OpenServiceW(scm, svc_wide.as_ptr(), SERVICE_STOP | SERVICE_QUERY_STATUS);
        if svc.is_null() {
            let err = std::io::Error::last_os_error();
            CloseServiceHandle(scm);
            bail!("{}", format_open_service_error(service_name, "stop", &err));
        }
        let mut status: SERVICE_STATUS = std::mem::zeroed();
        let ok = ControlService(svc, SERVICE_CONTROL_STOP, &mut status);
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(1062) {
                bail!("ControlService STOP('{service_name}') failed: {err}");
            }
        }
    }
    Ok(query_windows_service_status(service_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_nonexistent_service_reports_not_installed() {
        let snap = query_service_status("PiuLink_NonExistent_Service_Test_9999");
        assert!(!snap.installed);
        assert_eq!(snap.state, ServiceRunState::NotInstalled);
    }

    #[cfg(windows)]
    #[test]
    fn open_service_error_distinguishes_not_installed_access_denied_and_other() {
        let missing = snapshot_from_open_service_error("TestSvc", Some(1060));
        assert!(!missing.installed);
        assert_eq!(missing.state, ServiceRunState::NotInstalled);

        let denied = snapshot_from_open_service_error("TestSvc", Some(5));
        assert!(denied.installed, "ERROR_ACCESS_DENIED must not be misclassified as NotInstalled");
        assert_eq!(denied.state, ServiceRunState::AccessDenied);

        let other = snapshot_from_open_service_error("TestSvc", Some(1722));
        assert!(!other.installed);
        assert_eq!(other.state, ServiceRunState::Unknown);
    }

    #[cfg(windows)]
    #[test]
    fn open_service_failure_message_only_marks_error_5_as_access_denied() {
        let missing_err = anyhow::anyhow!(format_open_service_error(
            "TestSvc",
            "start",
            &std::io::Error::from_raw_os_error(1060),
        ));
        assert!(!is_access_denied_error(&missing_err));

        let denied_err = anyhow::anyhow!(format_open_service_error(
            "TestSvc",
            "start",
            &std::io::Error::from_raw_os_error(5),
        ));
        assert!(is_access_denied_error(&denied_err));
    }

    #[cfg(windows)]
    #[test]
    fn wait_child_with_timeout_kills_and_waits_on_try_wait_error_and_timeout() {
        // 1. try_wait returns Err -> must kill + wait before propagating error.
        let mut killed = false;
        let mut waited = false;
        let res: Result<u32> = wait_child_with_timeout(
            std::time::Duration::from_secs(1),
            std::time::Duration::from_millis(1),
            || Err(std::io::Error::new(std::io::ErrorKind::Other, "wait failed")),
            || killed = true,
            || waited = true,
            || "timeout".to_string(),
        );
        assert!(res.is_err());
        assert!(killed, "try_wait Err must kill child process");
        assert!(waited, "try_wait Err must wait child process");

        // 2. timeout -> must kill + wait before returning timeout error.
        let mut killed = false;
        let mut waited = false;
        let res: Result<u32> = wait_child_with_timeout(
            std::time::Duration::from_millis(5),
            std::time::Duration::from_millis(2),
            || Ok(None),
            || killed = true,
            || waited = true,
            || "timed out".to_string(),
        );
        assert!(res.is_err());
        assert!(killed, "timeout must kill child process");
        assert!(waited, "timeout must wait child process");

        // 3. normal exit -> must NOT kill or wait.
        let mut killed = false;
        let mut waited = false;
        let res = wait_child_with_timeout(
            std::time::Duration::from_secs(1),
            std::time::Duration::from_millis(1),
            || Ok(Some(42u32)),
            || killed = true,
            || waited = true,
            || "timeout".to_string(),
        )
        .unwrap();
        assert_eq!(res, 42);
        assert!(!killed);
        assert!(!waited);
    }
}
