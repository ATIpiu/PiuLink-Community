use std::ffi::OsStr;
use std::fs;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, HWND, LPARAM, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    CreateProcessW, GetCurrentProcess, GetCurrentProcessId, GetExitCodeProcess, OpenProcessToken,
    TerminateProcess, WaitForSingleObject, CREATE_NEW_CONSOLE, INFINITE, PROCESS_INFORMATION,
    STARTF_USESHOWWINDOW, STARTUPINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_HIDE, WM_APP};

use crate::local_service::LocalAssistService;
pub const WM_APP_CONNECTED: u32 = WM_APP + 1;
pub const WM_APP_EXITED: u32 = WM_APP + 2;

static MESHAGENT_BYTES: &[u8] = include_bytes!("../assets/meshagent64.exe");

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

    pub fn start(&mut self, hwnd: HWND) -> Result<u64, String> {
        self.cleanup();
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;

        let unique = unsafe { (GetTickCount64() ^ ((GetCurrentProcessId() as u64) << 16)) as u32 };
        let temp_dir = std::env::temp_dir().join(format!("PiuLinkAssist-{unique:08x}"));
        fs::create_dir_all(&temp_dir)
            .map_err(|e| format!("无法创建临时目录：{e}"))?;

        let agent_path = temp_dir.join("piulink-agent.exe");
        if let Err(e) = fs::write(&agent_path, MESHAGENT_BYTES) {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("无法写入临时协助组件：{e}"));
        }

        let job = unsafe { CreateJobObjectW(None, None) }.ok();
        if let Some(job_handle) = job {
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            unsafe {
                let _ = SetInformationJobObject(
                    job_handle,
                    JobObjectExtendedLimitInformation,
                    &limits as *const _ as *const _,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
            }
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
            if let Some(job_handle) = job {
                unsafe {
                    let _ = CloseHandle(job_handle);
                }
            }
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("无法启动底层协助通道：{e}"));
        }

        unsafe {
            let _ = CloseHandle(pi.hThread);
            if let Some(job_handle) = job {
                let _ = AssignProcessToJobObject(job_handle, pi.hProcess);
            }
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

        self.temp_dir = Some(temp_dir.clone());
        self.child_process = Some(pi.hProcess);
        self.child_pid = Some(pi.dwProcessId);
        self.job_object = job;
        self.local_service = match LocalAssistService::start(&temp_dir) {
            Ok(svc) => Some(svc),
            Err(e) => {
                eprintln!("[assist] local P2P assist service failed to start: {e}");
                None
            }
        };

        if dup_ok {
            let hwnd_raw = hwnd.0 as isize;
            let mon_raw = monitor_handle.0 as isize;
            thread::spawn(move || {
                let h = HANDLE(mon_raw as *mut _);
                let target_hwnd = HWND(hwnd_raw as *mut _);
                let wait_first = unsafe { WaitForSingleObject(h, 3500) };
                if wait_first == WAIT_TIMEOUT {
                    unsafe {
                        let _ = PostMessageW(
                            Some(target_hwnd),
                            WM_APP_CONNECTED,
                            WPARAM(gen as usize),
                            LPARAM(0),
                        );
                        let _ = WaitForSingleObject(h, INFINITE);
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
