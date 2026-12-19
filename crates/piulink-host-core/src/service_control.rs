//! Pure-Rust Windows Service Control Manager (SCM) & Session Guardian.
//!
//! Replaces C# `SunshineSessionGuardian.cs` and SCM service queries with direct
//! `advapi32` calls (`OpenSCManagerW`, `OpenServiceW`, `QueryServiceStatusEx`,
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

/// Evaluates whether the PiuLink streaming service is healthy or needs attention.
pub fn guardian_check() -> ServiceStatusSnapshot {
    let rust_svc = query_service_status(RUST_STREAM_SERVICE_NAME);
    if rust_svc.installed {
        return rust_svc;
    }
    query_service_status(LEGACY_SUNSHINE_SERVICE_NAME)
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
fn start_windows_service(service_name: &str) -> Result<ServiceStatusSnapshot> {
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
