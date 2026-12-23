//! ACL-protected Windows Named Pipes (overlapped full-duplex), UAC elevation, and local window launch.

#[cfg(windows)]
mod win {
    use anyhow::{anyhow, bail, Result};
    use std::io::{ErrorKind, Read, Write};
    use std::path::Path;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_CANCELLED,
        ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_MORE_DATA, ERROR_NO_DATA,
        ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE,
        INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_ELEVATION,
        TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE,
        FILE_FLAG_OVERLAPPED, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_ANONYMOUS,
        SECURITY_SQOS_PRESENT,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW,
        PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, TerminateProcess,
        WaitForSingleObject,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, ShellExecuteW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

    const STILL_ACTIVE: u32 = 259;

    fn wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct LocalMem(*mut core::ffi::c_void);
    impl Drop for LocalMem {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
    }

    struct OwnedHandle(HANDLE);
    unsafe impl Send for OwnedHandle {}
    unsafe impl Sync for OwnedHandle {}
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    /// Returns true if the current process token is elevated (Administrator).
    pub fn is_current_process_elevated() -> bool {
        let mut token: HANDLE = null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return false;
        }
        let _token_guard = OwnedHandle(token);
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut ret_len = 0u32;
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                (&mut elevation as *mut TOKEN_ELEVATION).cast(),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut ret_len,
            )
        };
        ok != 0 && elevation.TokenIsElevated != 0
    }

    fn build_protected_pipe_sd() -> Result<LocalMem> {
        let mut token: HANDLE = null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            bail!("OpenProcessToken failed: {}", unsafe { GetLastError() });
        }
        let _token_guard = OwnedHandle(token);
        let mut size = 0u32;
        unsafe {
            GetTokenInformation(token, TokenUser, null_mut(), 0, &mut size);
        }
        if (size as usize) < std::mem::size_of::<TOKEN_USER>() || size > 65536 {
            bail!("GetTokenInformation(TokenUser) size failed");
        }
        let mut buf = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
        if unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast(),
                size,
                &mut size,
            )
        } == 0
        {
            bail!("GetTokenInformation(TokenUser) failed");
        }
        let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
        let mut sid_ptr = null_mut();
        if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid_ptr) } == 0 {
            bail!("ConvertSidToStringSidW failed");
        }
        let _sid_guard = LocalMem(sid_ptr.cast());
        let len = (0..256)
            .find(|&i| unsafe { *sid_ptr.add(i) == 0 })
            .ok_or_else(|| anyhow!("Invalid SID string"))?;
        let sid = String::from_utf16(unsafe { std::slice::from_raw_parts(sid_ptr, len) })?;
        // Current user + Builtin Administrators: Full Control. Everyone else denied.
        let sddl = wide_null(&format!("D:P(A;;GA;;;{sid})(A;;GA;;;BA)"));
        let mut sd = null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            )
        } == 0
        {
            bail!("ConvertStringSecurityDescriptorToSecurityDescriptorW failed");
        }
        Ok(LocalMem(sd))
    }

    /// Overlapped full-duplex Windows Named Pipe handle.
    pub struct NamedPipeHandle {
        handle: HANDLE,
        is_server: bool,
        closed: AtomicBool,
        write_lock: Mutex<()>,
    }

    unsafe impl Send for NamedPipeHandle {}
    unsafe impl Sync for NamedPipeHandle {}

    impl NamedPipeHandle {
        pub fn create_server(pipe_name: &str, max_instances: u32) -> Result<Self> {
            let sd = build_protected_pipe_sd()?;
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: 0,
            };
            let full_name = format!(r"\\.\pipe\{pipe_name}");
            let full_w = wide_null(&full_name);
            let handle = unsafe {
                CreateNamedPipeW(
                    full_w.as_ptr(),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    max_instances.clamp(1, 255),
                    65536,
                    65536,
                    0,
                    &sa,
                )
            };
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                bail!(
                    "CreateNamedPipeW({pipe_name}) failed: {}",
                    unsafe { GetLastError() }
                );
            }
            Ok(Self {
                handle,
                is_server: true,
                closed: AtomicBool::new(false),
                write_lock: Mutex::new(()),
            })
        }

        pub fn connect_client(pipe_name: &str, timeout: Duration) -> Result<Self> {
            let full_name = format!(r"\\.\pipe\{pipe_name}");
            let full_w = wide_null(&full_name);
            let deadline = Instant::now() + timeout;
            loop {
                let handle = unsafe {
                    CreateFileW(
                        full_w.as_ptr(),
                        GENERIC_READ | GENERIC_WRITE,
                        0,
                        null(),
                        OPEN_EXISTING,
                        FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS,
                        null_mut(),
                    )
                };
                if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                    return Ok(Self {
                        handle,
                        is_server: false,
                        closed: AtomicBool::new(false),
                        write_lock: Mutex::new(()),
                    });
                }
                let err = unsafe { GetLastError() };
                if Instant::now() >= deadline {
                    bail!("Timed out connecting to named pipe '{pipe_name}' (last error {err})");
                }
                if err == ERROR_PIPE_BUSY {
                    let rem_ms = deadline
                        .saturating_duration_since(Instant::now())
                        .as_millis()
                        .clamp(1, 250) as u32;
                    unsafe {
                        WaitNamedPipeW(full_w.as_ptr(), rem_ms);
                    }
                } else if err == ERROR_FILE_NOT_FOUND {
                    std::thread::sleep(Duration::from_millis(25));
                } else {
                    bail!("CreateFileW({pipe_name}) failed: {err}");
                }
            }
        }

        /// Wait for a client to connect to this server pipe instance.
        /// Returns `Ok(true)` on connect, `Ok(false)` on timeout or stop signal.
        pub fn wait_for_connection(
            &self,
            timeout: Duration,
            stop: Option<&AtomicBool>,
        ) -> Result<bool> {
            let event = unsafe { CreateEventW(null(), 1, 0, null()) };
            if event.is_null() {
                bail!("CreateEventW failed");
            }
            let _event_guard = OwnedHandle(event);

            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            overlapped.hEvent = event;

            let ok = unsafe { ConnectNamedPipe(self.handle, &mut overlapped) };
            if ok != 0 {
                return Ok(true);
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_PIPE_CONNECTED {
                return Ok(true);
            }
            if err != ERROR_IO_PENDING {
                bail!("ConnectNamedPipe failed: {err}");
            }

            let deadline = Instant::now() + timeout;
            loop {
                if self.closed.load(Ordering::Acquire)
                    || stop.is_some_and(|s| s.load(Ordering::Acquire))
                {
                    unsafe {
                        CancelIoEx(self.handle, &overlapped);
                    }
                    let mut transferred = 0u32;
                    unsafe {
                        GetOverlappedResult(self.handle, &overlapped, &mut transferred, 1);
                    }
                    return Ok(false);
                }
                let rem = deadline.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    unsafe {
                        CancelIoEx(self.handle, &overlapped);
                    }
                    let mut transferred = 0u32;
                    unsafe {
                        GetOverlappedResult(self.handle, &overlapped, &mut transferred, 1);
                    }
                    return Ok(false);
                }
                let wait_ms = rem.as_millis().min(100) as u32;
                let rc = unsafe { WaitForSingleObject(event, wait_ms) };
                if rc == WAIT_OBJECT_0 {
                    let mut transferred = 0u32;
                    let res = unsafe {
                        GetOverlappedResult(self.handle, &overlapped, &mut transferred, 0)
                    };
                    if res != 0 {
                        return Ok(true);
                    }
                    let gerr = unsafe { GetLastError() };
                    bail!("ConnectNamedPipe GetOverlappedResult failed: {gerr}");
                }
            }
        }

        pub fn read_overlapped(
            &self,
            buf: &mut [u8],
            timeout: Option<Duration>,
        ) -> std::io::Result<usize> {
            if self.closed.load(Ordering::Acquire) {
                return Ok(0);
            }
            if buf.is_empty() {
                return Ok(0);
            }
            let event = unsafe { CreateEventW(null(), 1, 0, null()) };
            if event.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let _event_guard = OwnedHandle(event);

            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            overlapped.hEvent = event;
            let mut bytes_read = 0u32;

            let ok = unsafe {
                ReadFile(
                    self.handle,
                    buf.as_mut_ptr(),
                    buf.len().min(u32::MAX as usize) as u32,
                    &mut bytes_read,
                    &mut overlapped,
                )
            };
            if ok != 0 {
                return Ok(bytes_read as usize);
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_MORE_DATA {
                return Ok(bytes_read as usize);
            }
            if err == ERROR_BROKEN_PIPE || err == ERROR_NO_DATA {
                return Ok(0);
            }
            if err != ERROR_IO_PENDING {
                return Err(std::io::Error::from_raw_os_error(err as i32));
            }

            let wait_ms = timeout
                .map(|d| d.as_millis().min(u32::MAX as u128 - 1) as u32)
                .unwrap_or(windows_sys::Win32::System::Threading::INFINITE);
            let rc = unsafe { WaitForSingleObject(event, wait_ms) };
            if rc != WAIT_OBJECT_0 {
                unsafe {
                    CancelIoEx(self.handle, &overlapped);
                }
                let mut transferred = 0u32;
                let _ = unsafe {
                    GetOverlappedResult(self.handle, &overlapped, &mut transferred, 1)
                };
                if transferred > 0 {
                    return Ok(transferred as usize);
                }
                return Err(std::io::Error::new(ErrorKind::TimedOut, "pipe read timeout"));
            }

            let mut transferred = 0u32;
            let res =
                unsafe { GetOverlappedResult(self.handle, &overlapped, &mut transferred, 0) };
            if res != 0 {
                return Ok(transferred as usize);
            }
            let gerr = unsafe { GetLastError() };
            if gerr == ERROR_MORE_DATA {
                return Ok(transferred as usize);
            }
            if gerr == ERROR_BROKEN_PIPE || gerr == ERROR_NO_DATA {
                return Ok(0);
            }
            Err(std::io::Error::from_raw_os_error(gerr as i32))
        }

        pub fn write_all_overlapped(&self, mut data: &[u8]) -> std::io::Result<()> {
            let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
            if self.closed.load(Ordering::Acquire) {
                return Err(std::io::Error::new(ErrorKind::BrokenPipe, "pipe closed"));
            }
            let event = unsafe { CreateEventW(null(), 1, 0, null()) };
            if event.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let _event_guard = OwnedHandle(event);

            while !data.is_empty() {
                let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
                overlapped.hEvent = event;
                let mut written = 0u32;
                let ok = unsafe {
                    WriteFile(
                        self.handle,
                        data.as_ptr(),
                        data.len().min(u32::MAX as usize) as u32,
                        &mut written,
                        &mut overlapped,
                    )
                };
                let n = if ok != 0 {
                    written as usize
                } else {
                    let err = unsafe { GetLastError() };
                    if err != ERROR_IO_PENDING {
                        return Err(std::io::Error::from_raw_os_error(err as i32));
                    }
                    let rc = unsafe { WaitForSingleObject(event, 10_000) };
                    if rc != WAIT_OBJECT_0 {
                        unsafe {
                            CancelIoEx(self.handle, &overlapped);
                        }
                        let mut transferred = 0u32;
                        let _ = unsafe {
                            GetOverlappedResult(self.handle, &overlapped, &mut transferred, 1)
                        };
                        return Err(std::io::Error::new(
                            ErrorKind::TimedOut,
                            "pipe write timeout",
                        ));
                    }
                    let mut transferred = 0u32;
                    if unsafe {
                        GetOverlappedResult(self.handle, &overlapped, &mut transferred, 0)
                    } == 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                    transferred as usize
                };
                if n == 0 {
                    return Err(std::io::Error::new(ErrorKind::WriteZero, "pipe write zero"));
                }
                data = &data[n..];
            }
            Ok(())
        }

        pub fn flush_pipe(&self) -> std::io::Result<()> {
            if self.closed.load(Ordering::Acquire) {
                return Ok(());
            }
            let _ = unsafe { FlushFileBuffers(self.handle) };
            Ok(())
        }

        pub fn close(&self) {
            if !self.closed.swap(true, Ordering::AcqRel) {
                unsafe {
                    CancelIoEx(self.handle, null());
                    if self.is_server {
                        let _ = DisconnectNamedPipe(self.handle);
                    }
                }
            }
        }
    }

    impl Drop for NamedPipeHandle {
        fn drop(&mut self) {
            self.close();
            if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.handle);
                }
                self.handle = null_mut();
            }
        }
    }

    /// Adapter implementing `Read` + `Write` with an optional read timeout over `&NamedPipeHandle`.
    pub struct PipeIo<'a> {
        pub pipe: &'a NamedPipeHandle,
        pub read_timeout: Option<Duration>,
    }

    impl Read for PipeIo<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.pipe.read_overlapped(buf, self.read_timeout)
        }
    }

    impl Write for PipeIo<'_> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.pipe.write_all_overlapped(buf)?;
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.pipe.flush_pipe()
        }
    }

    #[derive(Debug)]
    pub enum ElevationError {
        Denied(String),
    }

    pub struct ElevatedProcess {
        handle: HANDLE,
    }

    unsafe impl Send for ElevatedProcess {}
    unsafe impl Sync for ElevatedProcess {}

    impl ElevatedProcess {
        pub fn spawn(cli_path: &Path, args: &str) -> std::result::Result<Self, ElevationError> {
            let verb = wide_null("runas");
            let file = wide_null(&cli_path.to_string_lossy());
            let params = wide_null(args);

            let mut sei: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
            sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            sei.fMask = SEE_MASK_NOCLOSEPROCESS;
            sei.lpVerb = verb.as_ptr();
            sei.lpFile = file.as_ptr();
            sei.lpParameters = params.as_ptr();
            sei.nShow = SW_HIDE as i32;

            let ok = unsafe { ShellExecuteExW(&mut sei) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err == ERROR_CANCELLED {
                    return Err(ElevationError::Denied(
                        "Administrator elevation was cancelled by the user.".to_string(),
                    ));
                }
                return Err(ElevationError::Denied(format!(
                    "Failed to launch elevated terminal helper (Win32 error {err})."
                )));
            }
            if sei.hProcess.is_null() {
                return Err(ElevationError::Denied(
                    "Failed to obtain elevated terminal helper process handle.".to_string(),
                ));
            }
            Ok(Self {
                handle: sei.hProcess,
            })
        }

        pub fn exit_code_if_exited(&self) -> Option<i32> {
            if self.handle.is_null() {
                return Some(-1);
            }
            let rc = unsafe { WaitForSingleObject(self.handle, 0) };
            if rc != WAIT_OBJECT_0 {
                return None;
            }
            let mut code = 0u32;
            if unsafe { GetExitCodeProcess(self.handle, &mut code) } != 0 && code != STILL_ACTIVE {
                Some(code as i32)
            } else {
                Some(-1)
            }
        }

        pub fn terminate(&self) {
            if !self.handle.is_null() {
                unsafe {
                    let _ = TerminateProcess(self.handle, 1);
                }
            }
        }
    }

    impl Drop for ElevatedProcess {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                unsafe {
                    CloseHandle(self.handle);
                }
                self.handle = null_mut();
            }
        }
    }

    pub fn launch_shell_open(exe: &Path, args: &str) -> Result<()> {
        let verb = wide_null("open");
        let file = wide_null(&exe.to_string_lossy());
        let params = wide_null(args);
        let rc = unsafe {
            ShellExecuteW(
                null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                params.as_ptr(),
                null(),
                SW_SHOWNORMAL as i32,
            )
        } as isize;
        if rc <= 32 {
            bail!("ShellExecuteW({}) failed with code {rc}", exe.display());
        }
        Ok(())
    }
}

#[cfg(windows)]
pub use win::{
    is_current_process_elevated, launch_shell_open, ElevatedProcess, ElevationError,
    NamedPipeHandle, PipeIo,
};
