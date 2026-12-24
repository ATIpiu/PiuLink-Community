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

/// Evaluates whether the PiuLink streaming service (`PiuLinkRustStream`) is installed and running.
/// Never falls back to `SunshineService` so standalone Sunshine installations cannot mask a missing
/// or stopped PiuLink service.
pub fn guardian_check() -> ServiceStatusSnapshot {
    query_service_status(RUST_STREAM_SERVICE_NAME)
}

/// Returns `true` when a standalone third-party `SunshineService` (whose `ImagePath` does not point
/// into `PiuLink Host`) is registered in the Windows Service Control Manager.
pub fn is_external_sunshine_service_installed() -> bool {
    #[cfg(windows)]
    {
        read_service_image_path(LEGACY_SUNSHINE_SERVICE_NAME)
            .is_some_and(|path| is_external_sunshine_image_path(&path))
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn is_external_sunshine_image_path(image_path: &str) -> bool {
    let trimmed = image_path.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    !lower.contains("piulink host") && !lower.contains("piulink-stream-service")
}

/// Verified health probe result for the local PiuLink streaming engine (`piulink-stream-host.exe`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalEngineProbe {
    /// True ONLY when `127.0.0.1:<port>` responds to `GET /serverinfo` with HTTP 200
    /// and proves it is this PiuLink host (not Sunshine, another app, or a hung socket).
    pub verified: bool,
    /// True when a raw TCP handshake to `127.0.0.1:<port>` succeeded.
    pub tcp_open: bool,
    /// True when at least one `piulink-stream-host.exe` process is currently running.
    pub worker_process_running: bool,
    /// PID of the process listening on `port`, if determinable.
    pub listener_pid: Option<u32>,
    /// Executable name of the process listening on `port`, if determinable.
    pub listener_process: Option<String>,
    /// Human-readable diagnostic detail when the port is occupied by another process,
    /// unresponsive, or belongs to a non-matching host.
    pub conflict_detail: Option<String>,
}

/// Performs an end-to-end verification of the local PiuLink streaming engine on `127.0.0.1:<port>`:
/// 1. Checks process table for `piulink-stream-host.exe` and identifies the TCP listener owner PID.
/// 2. Connects to `127.0.0.1:<port>` and issues `GET /serverinfo`.
/// 3. Verifies HTTP 200, PiuLink markers (`<piulink_control>1</piulink_control>`), and optional `uniqueid`.
pub fn probe_local_stream_engine(port: u16, expected_host_id: Option<&str>) -> LocalEngineProbe {
    use std::io::{Read, Write};
    use std::time::Duration;

    if port == 0 {
        return LocalEngineProbe {
            verified: false,
            tcp_open: false,
            worker_process_running: false,
            listener_pid: None,
            listener_process: None,
            conflict_detail: None,
        };
    }

    #[cfg(windows)]
    let (worker_process_running, listener_pid, listener_process) = {
        let proc_map = snapshot_process_map();
        let worker_running = proc_map
            .values()
            .any(|name| name.eq_ignore_ascii_case("piulink-stream-host.exe"));
        let pid = find_tcp_listener_pid(port);
        let owner = pid.and_then(|p| proc_map.get(&p).cloned());
        (worker_running, pid, owner)
    };
    #[cfg(not(windows))]
    let (worker_process_running, listener_pid, listener_process): (bool, Option<u32>, Option<String>) =
        (true, None, None);

    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = match std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(400)) {
        Ok(s) => s,
        Err(_) => {
            return LocalEngineProbe {
                verified: false,
                tcp_open: false,
                worker_process_running,
                listener_pid,
                listener_process,
                conflict_detail: None,
            };
        }
    };

    // If we know the exact process holding this listening port and it is NOT PiuLink, report immediately.
    if let Some(ref owner) = listener_process {
        if !is_piulink_engine_process_name(owner) {
            let detail = match listener_pid {
                Some(pid) => format!("端口 {port} 正被 {owner} (PID {pid}) 占用"),
                None => format!("端口 {port} 正被 {owner} 占用"),
            };
            return LocalEngineProbe {
                verified: false,
                tcp_open: true,
                worker_process_running,
                listener_pid,
                listener_process,
                conflict_detail: Some(detail),
            };
        }
    }

    let _ = stream.set_read_timeout(Some(Duration::from_millis(2000)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let req = format!(
        "GET /serverinfo HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return LocalEngineProbe {
            verified: false,
            tcp_open: true,
            worker_process_running,
            listener_pid,
            listener_process,
            conflict_detail: Some(format!("端口 {port} 虽已监听但写入探活请求失败")),
        };
    }
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    while buf.len() < 8192 {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(7).any(|w| w == b"</root>") {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    let resp = String::from_utf8_lossy(&buf);
    match verify_piulink_serverinfo_response(&resp, expected_host_id, port) {
        Ok(()) => {
            #[cfg(windows)]
            if listener_process.is_none() && !worker_process_running {
                return LocalEngineProbe {
                    verified: false,
                    tcp_open: true,
                    worker_process_running: false,
                    listener_pid,
                    listener_process,
                    conflict_detail: Some("未检测到 piulink-stream-host.exe 进程运行".to_string()),
                };
            }
            LocalEngineProbe {
                verified: true,
                tcp_open: true,
                worker_process_running,
                listener_pid,
                listener_process,
                conflict_detail: None,
            }
        }
        Err(reason) => {
            let detail = match (&listener_process, listener_pid) {
                (Some(owner), Some(pid)) => format!("{reason}（监听进程：{owner}，PID {pid}）"),
                (Some(owner), None) => format!("{reason}（监听进程：{owner}）"),
                _ => reason,
            };
            LocalEngineProbe {
                verified: false,
                tcp_open: true,
                worker_process_running,
                listener_pid,
                listener_process,
                conflict_detail: Some(detail),
            }
        }
    }
}

fn is_piulink_engine_process_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("piulink-stream-host.exe")
        || name.eq_ignore_ascii_case("piulink.engine.exe")
}

fn extract_xml_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim())
}

fn verify_piulink_serverinfo_response(
    resp: &str,
    expected_host_id: Option<&str>,
    port: u16,
) -> std::result::Result<(), String> {
    let Some(status_line) = resp.lines().next() else {
        return Err(format!("端口 {port} 虽已监听但串流引擎无响应"));
    };
    let mut parts = status_line.split_whitespace();
    let proto_ok = parts
        .next()
        .is_some_and(|p| p == "HTTP/1.0" || p == "HTTP/1.1");
    let status_ok = parts.next() == Some("200");
    if !(proto_ok && status_ok) {
        return Err(format!("端口 {port} 返回非正常 HTTP 状态（非 PiuLink 引擎或已异常）"));
    }

    let is_piulink_marker = resp.contains("<piulink_control>1</piulink_control>")
        || resp.contains("<PiuLinkDeviceAccess>");
    if !is_piulink_marker {
        if resp.contains("<root") && resp.contains("<uniqueid>") {
            return Err(format!(
                "端口 {port} 响应来自 Sunshine 或其他兼容服务，而非 PiuLink 串流引擎"
            ));
        }
        return Err(format!("端口 {port} 被其他 HTTP 服务占用，非 PiuLink 串流引擎"));
    }

    if let Some(expected) = expected_host_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(actual) = extract_xml_tag(resp, "uniqueid") {
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(format!(
                    "端口 {port} 响应的主机标识与本机配置不一致（可能存在旧残留进程）"
                ));
            }
        }
    }
    Ok(())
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
fn resolve_system_binary(rel: &str) -> String {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    let sys_dir = if len > 0 && (len as usize) < buf.len() {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        format!("{root}\\System32")
    };
    format!("{sys_dir}\\{rel}")
}

#[cfg(windows)]
fn run_sc_elevated(args: &[&str]) -> Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let sc_exe = resolve_system_binary("sc.exe").replace('\'', "''");
    let ps_exe = resolve_system_binary(r"WindowsPowerShell\v1.0\powershell.exe");
    let arg_list = args
        .iter()
        .map(|arg| format!("'{}'", arg.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(",");
    let ps_cmd = format!(
        "$p = Start-Process -FilePath '{sc_exe}' -ArgumentList @({arg_list}) -Verb RunAs -WindowStyle Hidden -Wait -PassThru; exit $p.ExitCode"
    );
    let child = std::cell::RefCell::new(
        std::process::Command::new(ps_exe)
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
        let min_size = std::mem::size_of::<QUERY_SERVICE_CONFIGW>();
        if (needed as usize) < min_size {
            CloseServiceHandle(svc);
            CloseServiceHandle(scm);
            return ServiceStartType::Unknown;
        }
        let word_count = (needed as usize).div_ceil(std::mem::size_of::<u64>());
        let mut buf = vec![0u64; word_count];
        let ok = QueryServiceConfigW(
            svc,
            buf.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>(),
            needed,
            &mut needed,
        );
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
        if ok == 0 || (needed as usize) < min_size {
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
        let is_access_denied = err
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.raw_os_error() == Some(5))
            || err.to_string().contains("(os error 5)");
        if !is_access_denied {
            eprintln!("service_control: failure recovery not ensured: {err}");
        }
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

#[cfg(windows)]
fn read_service_image_path(service_name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
        REG_EXPAND_SZ, REG_SZ,
    };

    let subkey = to_wide_null(&format!(
        r"SYSTEM\CurrentControlSet\Services\{service_name}"
    ));
    let val_name = to_wide_null("ImagePath");
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            0,
            KEY_READ,
            &mut hkey,
        ) != 0
        {
            return None;
        }
        let mut reg_type: u32 = 0;
        let mut size: u32 = 0;
        let rc = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            std::ptr::null_mut(),
            &mut reg_type,
            std::ptr::null_mut(),
            &mut size,
        );
        if rc != 0 || size < 2 || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) {
            RegCloseKey(hkey);
            return None;
        }
        let mut buf: Vec<u16> = vec![0; (size as usize + 1) / 2];
        let rc = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            std::ptr::null_mut(),
            &mut reg_type,
            buf.as_mut_ptr() as *mut u8,
            &mut size,
        );
        RegCloseKey(hkey);
        if rc != 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

#[cfg(windows)]
fn snapshot_process_map() -> std::collections::HashMap<u32, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let mut map = std::collections::HashMap::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return map;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                if !name.is_empty() {
                    map.insert(entry.th32ProcessID, name);
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    map
}

#[cfg(windows)]
fn ipv4_serves_loopback(local_addr_be: u32) -> Option<u8> {
    let ip = std::net::Ipv4Addr::from(u32::from_be(local_addr_be));
    if ip == std::net::Ipv4Addr::LOCALHOST {
        Some(3) // exact 127.0.0.1 match
    } else if ip.is_unspecified() {
        Some(2) // 0.0.0.0 wildcard
    } else {
        None // ignore unrelated NIC or P2P tunnel loopback aliases (e.g. 127.141.x.y)
    }
}

#[cfg(windows)]
fn ipv6_serves_ipv4_loopback(local_addr: [u8; 16]) -> Option<u8> {
    let ip = std::net::Ipv6Addr::from(local_addr);
    if ip.is_unspecified() {
        Some(1) // [::] dual-stack wildcard
    } else if ip.to_ipv4_mapped() == Some(std::net::Ipv4Addr::LOCALHOST) {
        Some(3) // ::ffff:127.0.0.1
    } else {
        None
    }
}

#[cfg(windows)]
fn find_tcp_listener_pid(port: u16) -> Option<u32> {
    use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID,
        MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

    let mut best: Option<(u8, u32)> = None;

    // Check IPv4 listeners that actually serve 127.0.0.1 (skip P2P tunnel aliases like 127.141.x.y).
    unsafe {
        let mut size: u32 = 0;
        let rc = GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut size,
            0,
            AF_INET as u32,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        );
        if rc == ERROR_INSUFFICIENT_BUFFER && size > 0 {
            let word_count = (size as usize).div_ceil(std::mem::size_of::<u64>());
            let mut buf = vec![0u64; word_count];
            let mut cap = size;
            if GetExtendedTcpTable(
                buf.as_mut_ptr().cast(),
                &mut cap,
                0,
                AF_INET as u32,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            ) == NO_ERROR
            {
                let buf_bytes = (cap as usize).min(buf.len() * std::mem::size_of::<u64>());
                if buf_bytes >= std::mem::size_of::<u32>() {
                    let count = buf.as_ptr().cast::<u32>().read() as usize;
                    let rows_offset = std::mem::offset_of!(MIB_TCPTABLE_OWNER_PID, table);
                    let needed_bytes = count
                        .checked_mul(std::mem::size_of::<MIB_TCPROW_OWNER_PID>())
                        .and_then(|n| rows_offset.checked_add(n));
                    if needed_bytes.is_some_and(|n| n <= buf_bytes) {
                        let rows_ptr = buf
                            .as_ptr()
                            .cast::<u8>()
                            .add(rows_offset)
                            .cast::<MIB_TCPROW_OWNER_PID>();
                        let rows = std::slice::from_raw_parts(rows_ptr, count);
                        for row in rows {
                            let local_port = u16::from_be((row.dwLocalPort & 0xFFFF) as u16);
                            if local_port == port && row.dwOwningPid != 0 {
                                if let Some(rank) = ipv4_serves_loopback(row.dwLocalAddr) {
                                    if best.is_none_or(|(b, _)| rank > b) {
                                        best = Some((rank, row.dwOwningPid));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Also inspect IPv6 / dual-stack listeners (e.g. [::]:48989).
    unsafe {
        let mut size: u32 = 0;
        let rc = GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut size,
            0,
            AF_INET6 as u32,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        );
        if rc == ERROR_INSUFFICIENT_BUFFER && size > 0 {
            let word_count = (size as usize).div_ceil(std::mem::size_of::<u64>());
            let mut buf = vec![0u64; word_count];
            let mut cap = size;
            if GetExtendedTcpTable(
                buf.as_mut_ptr().cast(),
                &mut cap,
                0,
                AF_INET6 as u32,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            ) == NO_ERROR
            {
                let buf_bytes = (cap as usize).min(buf.len() * std::mem::size_of::<u64>());
                if buf_bytes >= std::mem::size_of::<u32>() {
                    let count = buf.as_ptr().cast::<u32>().read() as usize;
                    let rows_offset = std::mem::offset_of!(MIB_TCP6TABLE_OWNER_PID, table);
                    let needed_bytes = count
                        .checked_mul(std::mem::size_of::<MIB_TCP6ROW_OWNER_PID>())
                        .and_then(|n| rows_offset.checked_add(n));
                    if needed_bytes.is_some_and(|n| n <= buf_bytes) {
                        let rows_ptr = buf
                            .as_ptr()
                            .cast::<u8>()
                            .add(rows_offset)
                            .cast::<MIB_TCP6ROW_OWNER_PID>();
                        let rows = std::slice::from_raw_parts(rows_ptr, count);
                        for row in rows {
                            let local_port = u16::from_be((row.dwLocalPort & 0xFFFF) as u16);
                            if local_port == port && row.dwOwningPid != 0 {
                                if let Some(rank) = ipv6_serves_ipv4_loopback(row.ucLocalAddr) {
                                    if best.is_none_or(|(b, _)| rank > b) {
                                        best = Some((rank, row.dwOwningPid));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    best.map(|(_, pid)| pid)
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

    #[test]
    fn verify_serverinfo_accepts_piulink_and_rejects_sunshine_or_mismatch() {
        let piulink_ok = "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\n\r\n\
            <root status_code=\"200\"><hostname>PC</hostname><uniqueid>abc-123</uniqueid>\
            <PiuLinkDeviceAccess>1</PiuLinkDeviceAccess><piulink_control>1</piulink_control></root>";
        assert!(verify_piulink_serverinfo_response(piulink_ok, Some("ABC-123"), 48989).is_ok());
        assert!(verify_piulink_serverinfo_response(piulink_ok, None, 48989).is_ok());

        // Mismatched host uniqueid (stale/residual process) must fail.
        let mismatch = verify_piulink_serverinfo_response(piulink_ok, Some("other-id"), 48989);
        assert!(mismatch.is_err());

        // Standalone Sunshine response lacks <piulink_control>1</piulink_control> and must fail.
        let sunshine_resp = "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\n\r\n\
            <root status_code=\"200\"><hostname>PC</hostname><uniqueid>sun-999</uniqueid>\
            <state>SUNSHINE_SERVER_FREE</state></root>";
        let sun_err = verify_piulink_serverinfo_response(sunshine_resp, None, 47989).unwrap_err();
        assert!(sun_err.contains("Sunshine"));

        // Empty / hung response must fail.
        assert!(verify_piulink_serverinfo_response("", None, 48989).is_err());
    }

    #[test]
    fn external_sunshine_image_path_distinguishes_piulink_from_standalone_sunshine() {
        assert!(is_external_sunshine_image_path(
            r#""C:\Program Files\Sunshine\tools\sunshinesvc.exe""#
        ));
        assert!(!is_external_sunshine_image_path(
            r#""C:\Program Files\ATIPiu Labs\PiuLink Host\engine\tools\sunshinesvc.exe""#
        ));
        assert!(!is_external_sunshine_image_path(""));
    }
}
