use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use rand::RngCore;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, HWND, LPARAM, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Threading::{
    CreateProcessW, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken,
    TerminateProcess, WaitForSingleObject, CREATE_NEW_CONSOLE, PROCESS_INFORMATION,
    STARTF_USESHOWWINDOW, STARTUPINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_HIDE, WM_APP};

use crate::local_service::LocalAssistService;
pub const WM_APP_CONNECTED: u32 = WM_APP + 1;
pub const WM_APP_EXITED: u32 = WM_APP + 2;

#[cfg(not(test))]
static MESHAGENT_BYTES: &[u8] = include_bytes!("../assets/meshagent64.exe");
#[cfg(test)]
static MESHAGENT_BYTES: &[u8] = b"";

pub fn is_administrator() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut _),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

pub fn machine_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows-PC".to_string())
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

#[link(name = "advapi32")]
extern "system" {
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        string_security_descriptor: *const u16,
        string_sd_revision: u32,
        security_descriptor: *mut *mut std::ffi::c_void,
        security_descriptor_size: *mut u32,
    ) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateDirectoryW(
        lp_path_name: *const u16,
        lp_security_attributes: *const SECURITY_ATTRIBUTES,
    ) -> i32;
    fn LocalFree(h_mem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
}

/// Creates a new directory with a protected DACL granting access exclusively to
/// SYSTEM and BUILTIN\Administrators so non-elevated processes cannot read
/// `p2p.json` or replace `piulink-agent.exe`.
fn create_admin_only_dir(path: &Path) -> Result<(), String> {
    const SDDL_REVISION_1: u32 = 1;
    let sddl = to_wide_null(OsStr::new("D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"));
    let mut sd: *mut std::ffi::c_void = std::ptr::null_mut();
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 || sd.is_null() {
        return Err(format!(
            "无法构造管理员独占安全描述符：{}",
            std::io::Error::last_os_error()
        ));
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: windows::Win32::Foundation::FALSE,
    };
    let path_w = to_wide_null(path.as_os_str());
    let created = unsafe { CreateDirectoryW(path_w.as_ptr(), &sa) };
    let last_err = std::io::Error::last_os_error();
    unsafe {
        let _ = LocalFree(sd);
    }
    if created == 0 {
        return Err(format!(
            "无法创建受保护的临时目录 {}：{last_err}",
            path.display()
        ));
    }
    Ok(())
}

fn create_protected_session_dir() -> Result<PathBuf, String> {
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    let program_data = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    let root = program_data.join("PiuLinkAssist");
    match fs::symlink_metadata(&root) {
        Ok(meta) => {
            if !meta.is_dir() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                return Err(format!(
                    "受保护根目录 {} 不是有效目录或存在重解析点",
                    root.display()
                ));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Err(err_msg) = create_admin_only_dir(&root) {
                match fs::symlink_metadata(&root) {
                    Ok(meta)
                        if meta.is_dir()
                            && (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0 => {}
                    _ => return Err(err_msg),
                }
            }
        }
        Err(e) => {
            return Err(format!(
                "无法检查受保护根目录 {}：{e}",
                root.display()
            ));
        }
    }
    let mut rnd = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut rnd);
    let mut hex = String::with_capacity(32);
    for b in rnd {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    let session_dir = root.join(format!("session-{hex}"));
    create_admin_only_dir(&session_dir)?;
    Ok(session_dir)
}

#[link(name = "iphlpapi")]
extern "system" {
    fn GetExtendedTcpTable(
        pTcpTable: *mut u8,
        pdwSize: *mut u32,
        bOrder: i32,
        ulAf: u32,
        TableClass: u32,
        Reserved: u32,
    ) -> u32;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MibTcpRowOwnerPid {
    dw_state: u32,
    dw_local_addr: u32,
    dw_local_port: u32,
    dw_remote_addr: u32,
    dw_remote_port: u32,
    dw_owning_pid: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MibTcp6RowOwnerPid {
    uc_local_addr: [u8; 16],
    dw_local_scope_id: u32,
    dw_local_port: u32,
    uc_remote_addr: [u8; 16],
    dw_remote_scope_id: u32,
    dw_remote_port: u32,
    dw_state: u32,
    dw_owning_pid: u32,
}

fn has_established_remote_tcp(pid: u32) -> bool {
    const AF_INET_VAL: u32 = 2;
    const AF_INET6_VAL: u32 = 23;
    const TCP_TABLE_OWNER_PID_ALL: u32 = 5;
    const MIB_TCP_STATE_ESTAB: u32 = 5;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

    if pid == 0 {
        return false;
    }

    // Check IPv4 table
    let mut size: u32 = 0;
    let rc = unsafe {
        GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut size,
            0,
            AF_INET_VAL,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    if (rc == 0 || rc == ERROR_INSUFFICIENT_BUFFER) && size >= 4 {
        let mut buf = vec![0u8; size as usize + 64];
        let mut buf_len = buf.len() as u32;
        if unsafe {
            GetExtendedTcpTable(
                buf.as_mut_ptr(),
                &mut buf_len,
                0,
                AF_INET_VAL,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        } == 0
        {
            let count = u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
            let row_sz = size_of::<MibTcpRowOwnerPid>();
            let avail = (buf_len as usize).saturating_sub(4) / row_sz;
            for i in 0..count.min(avail) {
                let row = unsafe {
                    std::ptr::read_unaligned(
                        buf.as_ptr().add(4 + i * row_sz) as *const MibTcpRowOwnerPid,
                    )
                };
                if row.dw_owning_pid == pid
                    && row.dw_state == MIB_TCP_STATE_ESTAB
                    && row.dw_remote_addr != 0
                    && row.dw_remote_addr != u32::from_be(0x7f00_0001)
                {
                    return true;
                }
            }
        }
    }

    // Check IPv6 table
    let mut size6: u32 = 0;
    let rc6 = unsafe {
        GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut size6,
            0,
            AF_INET6_VAL,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    if (rc6 == 0 || rc6 == ERROR_INSUFFICIENT_BUFFER) && size6 >= 4 {
        let mut buf = vec![0u8; size6 as usize + 128];
        let mut buf_len = buf.len() as u32;
        if unsafe {
            GetExtendedTcpTable(
                buf.as_mut_ptr(),
                &mut buf_len,
                0,
                AF_INET6_VAL,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        } == 0
        {
            let count = u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
            let row_sz = size_of::<MibTcp6RowOwnerPid>();
            let avail = (buf_len as usize).saturating_sub(4) / row_sz;
            for i in 0..count.min(avail) {
                let row = unsafe {
                    std::ptr::read_unaligned(
                        buf.as_ptr().add(4 + i * row_sz) as *const MibTcp6RowOwnerPid,
                    )
                };
                let is_zero = row.uc_remote_addr == [0u8; 16];
                let is_loopback =
                    row.uc_remote_addr == [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
                if row.dw_owning_pid == pid
                    && row.dw_state == MIB_TCP_STATE_ESTAB
                    && !is_zero
                    && !is_loopback
                {
                    return true;
                }
            }
        }
    }

    false
}

pub struct AgentController {
    temp_dir: Option<PathBuf>,
    child_process: Option<HANDLE>,
    child_pid: Option<u32>,
    job_object: Option<HANDLE>,
    local_service: Option<LocalAssistService>,
    generation: u64,
}

impl AgentController {
    pub fn new() -> Self {
        Self {
            temp_dir: None,
            child_process: None,
            child_pid: None,
            job_object: None,
            local_service: None,
            generation: 0,
        }
    }

    pub fn child_pid(&self) -> Option<u32> {
        self.child_pid
    }

    pub fn current_generation(&self) -> u64 {
        self.generation
    }

    pub fn is_p2p_active(&self) -> bool {
        self.local_service
            .as_ref()
            .is_some_and(LocalAssistService::is_p2p_active)
    }

    pub fn start(&mut self, hwnd: HWND) -> Result<u64, String> {
        self.cleanup();
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;

        let temp_dir = create_protected_session_dir()?;

        let agent_path = temp_dir.join("piulink-agent.exe");
        let write_res = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&agent_path)
            .and_then(|mut f| f.write_all(MESHAGENT_BYTES));
        if let Err(e) = write_res {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("无法写入临时协助组件：{e}"));
        }

        let job = unsafe { CreateJobObjectW(None, None) }.map_err(|e| {
            let _ = fs::remove_dir_all(&temp_dir);
            format!("无法创建进程作业对象：{e}")
        })?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if let Err(e) = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } {
            unsafe {
                let _ = CloseHandle(job);
            }
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("无法配置作业对象清理策略：{e}"));
        }

        let cmd_str = format!("\"{}\" connect", agent_path.display());
        let mut cmd_wide = to_wide_null(OsStr::new(&cmd_str));
        let dir_wide = to_wide_null(temp_dir.as_os_str());

        let mut si = STARTUPINFOW::default();
        si.cb = size_of::<STARTUPINFOW>() as u32;
        si.dwFlags = STARTF_USESHOWWINDOW;
        si.wShowWindow = SW_HIDE.0 as u16;

        let mut pi = PROCESS_INFORMATION::default();
        let launch_res = unsafe {
            CreateProcessW(
                PCWSTR::null(),
                Some(PWSTR(cmd_wide.as_mut_ptr())),
                None,
                None,
                false,
                CREATE_NEW_CONSOLE,
                None,
                PCWSTR(dir_wide.as_ptr()),
                &si,
                &mut pi,
            )
        };

        if let Err(e) = launch_res {
            unsafe {
                let _ = CloseHandle(job);
            }
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("无法启动底层协助通道：{e}"));
        }

        unsafe {
            let _ = CloseHandle(pi.hThread);
        }
        if let Err(e) = unsafe { AssignProcessToJobObject(job, pi.hProcess) } {
            unsafe {
                let _ = TerminateProcess(pi.hProcess, 1);
                let _ = WaitForSingleObject(pi.hProcess, 2000);
                let _ = CloseHandle(pi.hProcess);
                let _ = CloseHandle(job);
            }
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("无法将协助子进程绑定至作业对象：{e}"));
        }

        let mut monitor_handle = HANDLE::default();
        let dup_ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                pi.hProcess,
                GetCurrentProcess(),
                &mut monitor_handle,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
            .is_ok()
        };

        let local_svc = match LocalAssistService::start(&temp_dir) {
            Ok(svc) => svc,
            Err(e) => {
                if dup_ok {
                    unsafe {
                        let _ = CloseHandle(monitor_handle);
                    }
                }
                unsafe {
                    let _ = TerminateProcess(pi.hProcess, 1);
                    let _ = WaitForSingleObject(pi.hProcess, 2000);
                    let _ = CloseHandle(pi.hProcess);
                    let _ = CloseHandle(job);
                }
                let _ = fs::remove_dir_all(&temp_dir);
                return Err(format!("无法启动本地 P2P 协助服务：{e}"));
            }
        };

        self.temp_dir = Some(temp_dir.clone());
        self.child_process = Some(pi.hProcess);
        self.child_pid = Some(pi.dwProcessId);
        self.job_object = Some(job);
        self.local_service = Some(local_svc);

        if dup_ok {
            let hwnd_raw = hwnd.0 as isize;
            let mon_raw = monitor_handle.0 as isize;
            let child_pid = pi.dwProcessId;
            thread::spawn(move || {
                let h = HANDLE(mon_raw as *mut _);
                let target_hwnd = HWND(hwnd_raw as *mut _);
                let mut connected_announced = false;
                loop {
                    let wait_rc = unsafe { WaitForSingleObject(h, 300) };
                    if wait_rc != WAIT_TIMEOUT {
                        break;
                    }
                    if !connected_announced && has_established_remote_tcp(child_pid) {
                        connected_announced = true;
                        unsafe {
                            let _ = PostMessageW(
                                Some(target_hwnd),
                                WM_APP_CONNECTED,
                                WPARAM(gen as usize),
                                LPARAM(0),
                            );
                        }
                    }
                }
                let mut exit_code = 0u32;
                unsafe {
                    let _ = GetExitCodeProcess(h, &mut exit_code);
                    let _ = CloseHandle(h);
                    let _ = PostMessageW(
                        Some(target_hwnd),
                        WM_APP_EXITED,
                        WPARAM(gen as usize),
                        LPARAM(exit_code as isize),
                    );
                }
            });
        }

        Ok(gen)
    }

    pub fn cleanup(&mut self) {
        self.child_pid = None;
        if let Some(mut svc) = self.local_service.take() {
            svc.stop();
        }
        if let Some(h) = self.child_process.take() {
            unsafe {
                let _ = TerminateProcess(h, 1);
                let _ = WaitForSingleObject(h, 2000);
                let _ = CloseHandle(h);
            }
        }
        if let Some(job) = self.job_object.take() {
            unsafe {
                let _ = CloseHandle(job);
            }
        }
        if let Some(dir) = self.temp_dir.take() {
            for _ in 0..6 {
                if fs::remove_dir_all(&dir).is_ok() {
                    break;
                }
                thread::sleep(Duration::from_millis(40));
            }
        }
    }
}

impl Drop for AgentController {
    fn drop(&mut self) {
        self.cleanup();
    }
}
