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
            let _ = stop_service_with_fallback(service_name);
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
    let output = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &ps_cmd,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if !output.status.success() {
        bail!(
            "Elevated sc.exe {:?} failed (exit={:?}).",
            args,
            output.status.code()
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
            let not_installed = err.raw_os_error() == Some(1060);
            return ServiceStatusSnapshot {
                service_name: service_name.to_string(),
                installed: false,
                state: if not_installed {
                    ServiceRunState::NotInstalled
                } else {
                    ServiceRunState::Unknown
                },
                pid: None,
            };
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
        let _ = ChangeServiceConfig2W(
            svc,
            SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
            (&flag as *const SERVICE_FAILURE_ACTIONS_FLAG).cast(),
        );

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
    let _ = ensure_windows_failure_recovery(service_name);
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
            CloseServiceHandle(scm);
            bail!("Service '{service_name}' not found or access denied.");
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
            CloseServiceHandle(scm);
            bail!("Service '{service_name}' not found or access denied.");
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
}
