//! Windows Pseudo Console (ConPTY) process host.

#[cfg(windows)]
mod win {
    use anyhow::{anyhow, bail, Result};
    use std::fs::File;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use std::path::Path;
    use std::ptr::{null, null_mut};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, S_OK};
    use windows_sys::Win32::System::Console::{
        ClosePseudoConsole, CreatePseudoConsole, ResizePseudoConsole, COORD, HPCON,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
        InitializeProcThreadAttributeList, TerminateProcess, UpdateProcThreadAttribute,
        WaitForSingleObject, EXTENDED_STARTUPINFO_PRESENT, INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST,
        PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
    };

    // PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE = 0x00020016
    const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;
    const STILL_ACTIVE: u32 = 259;

    struct ConPtyShared {
        pseudo_console: HPCON,
        process_handle: Option<Arc<OwnedHandle>>,
        exited: bool,
        exit_code: Option<i32>,
    }

    // SAFETY: HPCON and Arc<OwnedHandle> are process-wide kernel handles synchronized via Mutex.
    unsafe impl Send for ConPtyShared {}
    unsafe impl Sync for ConPtyShared {}

    pub struct ConPtyProcess {
        pid: u32,
        shared: Arc<(Mutex<ConPtyShared>, Condvar)>,
        input_writer: Option<File>,
        output_reader: Option<File>,
        waiter: Option<std::thread::JoinHandle<()>>,
    }

    fn wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    impl ConPtyProcess {
        pub fn start(
            command_line: &str,
            cols: u16,
            rows: u16,
            working_dir: Option<&Path>,
        ) -> Result<Self> {
            let clamped_cols = cols.clamp(10, 500) as i16;
            let clamped_rows = rows.clamp(4, 500) as i16;

            let mut input_read: HANDLE = null_mut();
            let mut input_write: HANDLE = null_mut();
            let mut output_read: HANDLE = null_mut();
            let mut output_write: HANDLE = null_mut();

            if unsafe { CreatePipe(&mut input_read, &mut input_write, null(), 0) } == 0 {
                bail!("CreatePipe(input) failed: {}", unsafe { GetLastError() });
            }
            if unsafe { CreatePipe(&mut output_read, &mut output_write, null(), 0) } == 0 {
                unsafe {
                    CloseHandle(input_read);
                    CloseHandle(input_write);
                }
                bail!("CreatePipe(output) failed: {}", unsafe { GetLastError() });
            }

            let mut pseudo_console: HPCON = 0;
            let size = COORD {
                X: clamped_cols,
                Y: clamped_rows,
            };
            let hr = unsafe { CreatePseudoConsole(size, input_read, output_write, 0, &mut pseudo_console) };
            // Parent closes the ConPTY-owned ends immediately so EOF propagates on close.
            unsafe {
                CloseHandle(input_read);
                CloseHandle(output_write);
            }
            if hr != S_OK {
                unsafe {
                    CloseHandle(input_write);
                    CloseHandle(output_read);
                }
                bail!("CreatePseudoConsole failed with HRESULT 0x{:08X}", hr as u32);
            }

            let mut attr_size: usize = 0;
            unsafe {
                InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut attr_size);
            }
            if attr_size == 0 {
                unsafe {
                    ClosePseudoConsole(pseudo_console);
                    CloseHandle(input_write);
                    CloseHandle(output_read);
                }
                bail!("InitializeProcThreadAttributeList returned 0 size");
            }

            let mut attr_buf = vec![0usize; attr_size.div_ceil(std::mem::size_of::<usize>())];
            let attr_list = attr_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
            if unsafe { InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size) } == 0 {
                unsafe {
                    ClosePseudoConsole(pseudo_console);
                    CloseHandle(input_write);
                    CloseHandle(output_read);
                }
                bail!("InitializeProcThreadAttributeList failed: {}", unsafe {
                    GetLastError()
                });
            }

            let update_ok = unsafe {
                UpdateProcThreadAttribute(
                    attr_list,
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                    pseudo_console as *const core::ffi::c_void,
                    std::mem::size_of::<HPCON>(),
                    null_mut(),
                    null_mut(),
                )
            };
            if update_ok == 0 {
                let err = unsafe { GetLastError() };
                unsafe {
                    DeleteProcThreadAttributeList(attr_list);
                    ClosePseudoConsole(pseudo_console);
                    CloseHandle(input_write);
                    CloseHandle(output_read);
                }
                bail!("UpdateProcThreadAttribute(PSEUDOCONSOLE) failed: {err}");
            }

            let mut startup_ex: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
            startup_ex.StartupInfo = STARTUPINFOW {
                cb: std::mem::size_of::<STARTUPINFOEXW>() as u32,
                // Zero out std handles with STARTF_USESTDHANDLES so child binds to ConPTY
                // even when parent process has redirected stdio (e.g., cargo test).
                dwFlags: STARTF_USESTDHANDLES,
                ..unsafe { std::mem::zeroed() }
            };
            startup_ex.lpAttributeList = attr_list;

            let mut cmd_wide = wide_null(command_line);
            let cwd_wide = working_dir
                .filter(|p| p.is_dir())
                .map(|p| wide_null(&p.to_string_lossy()))
                .or_else(|| {
                    std::env::var("USERPROFILE")
                        .ok()
                        .filter(|p| Path::new(p).is_dir())
                        .map(|p| wide_null(&p))
                });
            let cwd_ptr = cwd_wide.as_ref().map_or(null(), |v| v.as_ptr());

            let mut proc_info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
            let created = unsafe {
                CreateProcessW(
                    null(),
                    cmd_wide.as_mut_ptr(),
                    null(),
                    null(),
                    0,
                    EXTENDED_STARTUPINFO_PRESENT,
                    null(),
                    cwd_ptr,
                    &startup_ex.StartupInfo,
                    &mut proc_info,
                )
            };
            let create_err = if created == 0 {
                unsafe { GetLastError() }
            } else {
                0
            };
            unsafe {
                DeleteProcThreadAttributeList(attr_list);
            }
            if created == 0 {
                unsafe {
                    ClosePseudoConsole(pseudo_console);
                    CloseHandle(input_write);
                    CloseHandle(output_read);
                }
                bail!("CreateProcessW('{command_line}') failed: {create_err}");
            }

            let pid = proc_info.dwProcessId;
            if !proc_info.hThread.is_null() {
                unsafe {
                    CloseHandle(proc_info.hThread);
                }
            }
            let process_handle = if !proc_info.hProcess.is_null() {
                Some(Arc::new(unsafe {
                    OwnedHandle::from_raw_handle(proc_info.hProcess as RawHandle)
                }))
            } else {
                None
            };
            let input_writer = unsafe { File::from_raw_handle(input_write as RawHandle) };
            let output_reader = unsafe { File::from_raw_handle(output_read as RawHandle) };

            let shared = Arc::new((
                Mutex::new(ConPtyShared {
                    pseudo_console,
                    process_handle: process_handle.clone(),
                    exited: false,
                    exit_code: None,
                }),
                Condvar::new(),
            ));

            // Spawn waiter thread that closes HPCON on exit so output_reader gets EOF cleanly.
            let waiter_shared = shared.clone();
            let waiter = match std::thread::Builder::new()
                .name(format!("conpty-wait-{pid}"))
                .spawn(move || {
                    let proc_handle = {
                        let guard = waiter_shared.0.lock().unwrap_or_else(|e| e.into_inner());
                        guard.process_handle.clone()
                    };
                    let mut exit_code: i32 = -1;
                    if let Some(handle) = proc_handle {
                        let raw = handle.as_raw_handle() as HANDLE;
                        unsafe {
                            WaitForSingleObject(raw, INFINITE);
                            let mut raw_code = 0u32;
                            if GetExitCodeProcess(raw, &mut raw_code) != 0
                                && raw_code != STILL_ACTIVE
                            {
                                exit_code = raw_code as i32;
                            }
                        }
                    }
                    let hpcon = {
                        let mut guard = waiter_shared.0.lock().unwrap_or_else(|e| e.into_inner());
                        guard.exited = true;
                        guard.exit_code = Some(exit_code);
                        let h = guard.pseudo_console;
                        guard.pseudo_console = 0;
                        waiter_shared.1.notify_all();
                        h
                    };
                    if hpcon != 0 {
                        unsafe {
                            ClosePseudoConsole(hpcon);
                        }
                    }
                }) {
                Ok(handle) => handle,
                Err(e) => {
                    if let Some(handle) = process_handle {
                        unsafe {
                            let _ = TerminateProcess(handle.as_raw_handle() as HANDLE, 1);
                        }
                    }
                    let hpcon = {
                        let mut guard = shared.0.lock().unwrap_or_else(|ex| ex.into_inner());
                        let h = guard.pseudo_console;
                        guard.pseudo_console = 0;
                        guard.process_handle.take();
                        h
                    };
                    if hpcon != 0 {
                        unsafe {
                            ClosePseudoConsole(hpcon);
                        }
                    }
                    drop(input_writer);
                    drop(output_reader);
                    return Err(anyhow!("Failed to spawn ConPTY exit waiter: {e}"));
                }
            };

            Ok(Self {
                pid,
                shared,
                input_writer: Some(input_writer),
                output_reader: Some(output_reader),
                waiter: Some(waiter),
            })
        }

        pub fn pid(&self) -> u32 {
            self.pid
        }

        pub fn take_io(&mut self) -> (Option<File>, Option<File>) {
            (self.input_writer.take(), self.output_reader.take())
        }

        pub fn resize(&self, cols: u16, rows: u16) {
            let guard = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
            if guard.pseudo_console == 0 || guard.exited {
                return;
            }
            let size = COORD {
                X: cols.clamp(10, 500) as i16,
                Y: rows.clamp(4, 500) as i16,
            };
            unsafe {
                let _ = ResizePseudoConsole(guard.pseudo_console, size);
            }
        }

        pub fn terminate(&self) {
            let (proc_handle, hpcon) = {
                let mut guard = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
                let p = guard.process_handle.clone();
                let h = guard.pseudo_console;
                guard.pseudo_console = 0;
                (p, h)
            };
            if let Some(handle) = proc_handle {
                unsafe {
                    let _ = TerminateProcess(handle.as_raw_handle() as HANDLE, 1);
                }
            }
            if hpcon != 0 {
                unsafe {
                    ClosePseudoConsole(hpcon);
                }
            }
        }

        pub fn wait_exit_timeout(&self, timeout: Duration) -> Option<i32> {
            let guard = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
            if guard.exited {
                return guard.exit_code;
            }
            let (guard, _) = self
                .shared
                .1
                .wait_timeout_while(guard, timeout, |s| !s.exited)
                .unwrap_or_else(|e| e.into_inner());
            guard.exit_code
        }
    }

    impl Drop for ConPtyProcess {
        fn drop(&mut self) {
            self.terminate();
            self.input_writer.take();
            self.output_reader.take();
            if let Some(waiter) = self.waiter.take() {
                let _ = waiter.join();
            }
            let mut guard = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
            guard.process_handle.take();
        }
    }
}

#[cfg(windows)]
pub use win::ConPtyProcess;

#[cfg(all(test, windows))]
mod tests {
    use super::ConPtyProcess;
    use std::time::Duration;

    #[test]
    fn conpty_terminate_and_drop_closes_handles_without_race() {
        let proc = ConPtyProcess::start("cmd.exe /c exit 0", 80, 24, None)
            .expect("spawn short cmd under ConPTY");
        let code = proc.wait_exit_timeout(Duration::from_secs(5));
        assert_eq!(code, Some(0));
        drop(proc);

        let proc2 = ConPtyProcess::start("cmd.exe /c ping -n 10 127.0.0.1 >nul", 80, 24, None)
            .expect("spawn long cmd under ConPTY");
        proc2.terminate();
        drop(proc2);
    }
}
