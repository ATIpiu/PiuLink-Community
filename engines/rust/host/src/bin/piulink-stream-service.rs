use std::{
    ffi::OsStr,
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::*,
    System::{Environment::*, JobObjects::*, RemoteDesktop::*, Services::*, Threading::*},
};

static STOP: AtomicBool = AtomicBool::new(false);
fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}
fn checked(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
struct Environment(*mut std::ffi::c_void);
impl Drop for Environment {
    fn drop(&mut self) {
        unsafe {
            DestroyEnvironmentBlock(self.0);
        }
    }
}
struct Worker {
    session: u32,
    process: OwnedHandle,
    job: OwnedHandle,
}
impl Worker {
    fn start(session: u32) -> io::Result<Self> {
        let executable = std::env::current_exe()?.with_file_name("piulink-stream-host.exe");
        let app = wide(executable.as_os_str());
        let cwd = wide(executable.parent().unwrap().as_os_str());
        let mut args = wide(OsStr::new("piulink-stream-host.exe --installed"));
        let mut desktop = wide(OsStr::new("winsta0\\default"));
        unsafe {
            let mut raw = null_mut();
            checked(WTSQueryUserToken(session, &mut raw))?;
            let token = OwnedHandle::from_raw_handle(raw);
            let mut env = null_mut();
            checked(CreateEnvironmentBlock(&mut env, token.as_raw_handle(), 0))?;
            let environment = Environment(env);
            let raw_job = CreateJobObjectW(null(), null());
            if raw_job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = OwnedHandle::from_raw_handle(raw_job);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            checked(SetInformationJobObject(
                raw_job,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of_val(&limits) as u32,
            ))?;
            let startup = STARTUPINFOW {
                cb: size_of::<STARTUPINFOW>() as u32,
                lpDesktop: desktop.as_mut_ptr(),
                ..Default::default()
            };
            let mut info = PROCESS_INFORMATION::default();
            checked(CreateProcessAsUserW(
                token.as_raw_handle(),
                app.as_ptr(),
                args.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
                environment.0,
                cwd.as_ptr(),
                &startup,
                &mut info,
            ))?;
            let process = OwnedHandle::from_raw_handle(info.hProcess);
            let thread = OwnedHandle::from_raw_handle(info.hThread);
            if let Err(e) = checked(AssignProcessToJobObject(raw_job, info.hProcess)) {
                TerminateProcess(info.hProcess, 1);
                return Err(e);
            }
            if ResumeThread(thread.as_raw_handle()) == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                session,
                process,
                job,
            })
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        unsafe {
            TerminateJobObject(self.job.as_raw_handle(), 0);
            WaitForSingleObject(self.process.as_raw_handle(), 5000);
        }
    }
}
unsafe extern "system" fn control(
    code: u32,
    _: u32,
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
) -> u32 {
    match code {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => STOP.store(true, Ordering::Release),
        SERVICE_CONTROL_INTERROGATE => {}
        _ => return ERROR_CALL_NOT_IMPLEMENTED,
    }
    NO_ERROR
}
unsafe extern "system" fn service_main(_: u32, _: *mut *mut u16) {
    let name = wide(OsStr::new("PiuLinkRustStream"));
    let handle = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control), null_mut()) };
    if handle.is_null() {
        return;
    }
    let report = |state, controls, hint| {
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: controls,
            dwWaitHint: hint,
            ..Default::default()
        };
        unsafe { SetServiceStatus(handle, &status) }
    };
    report(
        SERVICE_RUNNING,
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
        0,
    );
    let mut worker: Option<Worker> = None;
    let mut retry = std::time::Instant::now();
    while !STOP.load(Ordering::Acquire) {
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        if worker.as_ref().is_some_and(|w| {
            w.session != session
                || unsafe { WaitForSingleObject(w.process.as_raw_handle(), 0) } != WAIT_TIMEOUT
        }) {
            worker.take();
        }
        if worker.is_none()
            && session != u32::MAX
            && session != 0
            && std::time::Instant::now() >= retry
        {
            worker = Worker::start(session).ok();
            retry = std::time::Instant::now() + Duration::from_secs(5);
        }
        thread::sleep(Duration::from_millis(250));
    }
    report(SERVICE_STOP_PENDING, 0, 6000);
    drop(worker);
    report(SERVICE_STOPPED, 0, 0);
}
fn main() -> io::Result<()> {
    let mut name = wide(OsStr::new("PiuLinkRustStream"));
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    checked(unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) })
}
