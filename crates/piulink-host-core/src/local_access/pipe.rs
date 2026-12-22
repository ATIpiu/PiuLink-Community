use super::runtime::HostRuntimeState;
#[cfg(windows)]
use super::shell::wide;
use super::wire::{WireReply, WireRequest, MAX_REPLY_BYTES, MAX_REQUEST_BYTES};
use anyhow::{anyhow, bail, Result};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub fn full_pipe_path(pipe_name: &str) -> String {
    if pipe_name.starts_with(r"\\.\pipe\") {
        pipe_name.to_string()
    } else {
        format!(r"\\.\pipe\{pipe_name}")
    }
}

#[cfg(windows)]
fn read_exact_with_deadline(
    handle: windows_sys::Win32::Foundation::HANDLE,
    mut buf: &mut [u8],
    deadline: std::time::Instant,
) -> std::io::Result<()> {
    use std::ptr::null_mut;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_BROKEN_PIPE, ERROR_NO_DATA};
    use windows_sys::Win32::Storage::FileSystem::ReadFile;
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;

    while !buf.is_empty() {
        let mut avail = 0u32;
        let peek_ok = unsafe {
            PeekNamedPipe(handle, null_mut(), 0, null_mut(), &mut avail, null_mut())
        };
        if peek_ok == 0 {
            let code = unsafe { GetLastError() };
            if code == ERROR_BROKEN_PIPE || code == ERROR_NO_DATA {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            return Err(std::io::Error::from_raw_os_error(code as i32));
        }
        if avail == 0 {
            if Instant::now() >= deadline {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let to_read = (buf.len() as u32).min(avail);
        let mut read = 0u32;
        let ok = unsafe { ReadFile(handle, buf.as_mut_ptr(), to_read, &mut read, null_mut()) };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            if code == ERROR_BROKEN_PIPE || code == ERROR_NO_DATA {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            return Err(std::io::Error::from_raw_os_error(code as i32));
        }
        if read == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        buf = &mut buf[read as usize..];
    }
    Ok(())
}

#[cfg(windows)]
fn read_exact_overlapped_with_deadline(
    handle: windows_sys::Win32::Foundation::HANDLE,
    mut buf: &mut [u8],
    deadline: std::time::Instant,
) -> std::io::Result<()> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::null_mut;
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{
        GetLastError, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Storage::FileSystem::ReadFile;
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

    let event_raw = unsafe { CreateEventW(null_mut(), 1, 0, null_mut()) };
    if event_raw.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let event = unsafe { OwnedHandle::from_raw_handle(event_raw) };

    while !buf.is_empty() {
        let now = Instant::now();
        if now >= deadline {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.hEvent = event.as_raw_handle();
        let mut read = 0u32;
        let ok = unsafe {
            ReadFile(
                handle,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut read,
                &mut overlapped,
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            if code == ERROR_IO_PENDING {
                let remaining_ms = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(u32::MAX as u128) as u32;
                let wait_rc = unsafe { WaitForSingleObject(event.as_raw_handle(), remaining_ms) };
                if wait_rc == WAIT_TIMEOUT {
                    unsafe {
                        CancelIoEx(handle, &overlapped);
                        let _ = GetOverlappedResult(handle, &overlapped, &mut read, 1);
                    }
                    return Err(std::io::ErrorKind::TimedOut.into());
                }
                if wait_rc != WAIT_OBJECT_0 {
                    let wait_err = unsafe { GetLastError() };
                    unsafe {
                        CancelIoEx(handle, &overlapped);
                        let _ = GetOverlappedResult(handle, &overlapped, &mut read, 1);
                    }
                    return Err(std::io::Error::from_raw_os_error(wait_err as i32));
                }
                let res_ok = unsafe { GetOverlappedResult(handle, &overlapped, &mut read, 0) };
                if res_ok == 0 {
                    let res_code = unsafe { GetLastError() };
                    if res_code == ERROR_BROKEN_PIPE
                        || res_code == ERROR_NO_DATA
                        || res_code == ERROR_OPERATION_ABORTED
                    {
                        return Err(std::io::ErrorKind::UnexpectedEof.into());
                    }
                    return Err(std::io::Error::from_raw_os_error(res_code as i32));
                }
            } else if code == ERROR_BROKEN_PIPE || code == ERROR_NO_DATA {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            } else {
                return Err(std::io::Error::from_raw_os_error(code as i32));
            }
        }
        if read == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        buf = &mut buf[read as usize..];
    }
    Ok(())
}

#[cfg(windows)]
fn write_all_overlapped_with_deadline(
    handle: windows_sys::Win32::Foundation::HANDLE,
    mut buf: &[u8],
    deadline: std::time::Instant,
) -> std::io::Result<()> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::null_mut;
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{
        GetLastError, ERROR_IO_PENDING, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Storage::FileSystem::WriteFile;
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

    let event_raw = unsafe { CreateEventW(null_mut(), 1, 0, null_mut()) };
    if event_raw.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let event = unsafe { OwnedHandle::from_raw_handle(event_raw) };

    while !buf.is_empty() {
        if Instant::now() >= deadline {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.hEvent = event.as_raw_handle();
        let mut written = 0u32;
        let ok = unsafe {
            WriteFile(
                handle,
                buf.as_ptr(),
                buf.len() as u32,
                &mut written,
                &mut overlapped,
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            if code == ERROR_IO_PENDING {
                let remaining_ms = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(u32::MAX as u128) as u32;
                let wait_rc = unsafe { WaitForSingleObject(event.as_raw_handle(), remaining_ms) };
                if wait_rc == WAIT_TIMEOUT {
                    unsafe {
                        CancelIoEx(handle, &overlapped);
                        let _ = GetOverlappedResult(handle, &overlapped, &mut written, 1);
                    }
                    return Err(std::io::ErrorKind::TimedOut.into());
                }
                if wait_rc != WAIT_OBJECT_0 {
                    let wait_err = unsafe { GetLastError() };
                    unsafe {
                        CancelIoEx(handle, &overlapped);
                        let _ = GetOverlappedResult(handle, &overlapped, &mut written, 1);
                    }
                    return Err(std::io::Error::from_raw_os_error(wait_err as i32));
                }
                let res_ok = unsafe { GetOverlappedResult(handle, &overlapped, &mut written, 0) };
                if res_ok == 0 {
                    return Err(std::io::Error::last_os_error());
                }
            } else {
                return Err(std::io::Error::from_raw_os_error(code as i32));
            }
        }
        if written == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        buf = &buf[written as usize..];
    }
    Ok(())
}

/// Real Windows Named Pipe server implementing `LocalAccessServer`.
#[cfg(windows)]
pub struct LocalAccessServer {
    pipe_path: String,
    state: Arc<Mutex<HostRuntimeState>>,
    stop: Arc<AtomicBool>,
}

#[cfg(windows)]
impl LocalAccessServer {
    pub fn new(pipe_name: &str, state: Arc<Mutex<HostRuntimeState>>) -> Self {
        let stop = state
            .lock()
            .map(|s| s.shutdown_requested.clone())
            .unwrap_or_else(|_| Arc::new(AtomicBool::new(false)));
        Self {
            pipe_path: full_pipe_path(pipe_name),
            state,
            stop,
        }
    }

    pub fn pipe_path(&self) -> &str {
        &self.pipe_path
    }

    /// Runs the named pipe accept loop until `stop` (or `exit` command) is signaled.
    pub fn serve_blocking(&self) -> Result<()> {
        use std::ffi::c_void;
        use std::fs::OpenOptions;
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use std::ptr::null_mut;
        use std::time::{Duration, Instant};
        use windows_sys::Win32::Foundation::{
            GetLastError, LocalFree, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE,
            INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
        };
        use windows_sys::Win32::Security::Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        };
        use windows_sys::Win32::Security::{
            GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        };
        use windows_sys::Win32::Storage::FileSystem::{
            FlushFileBuffers, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
            PIPE_ACCESS_DUPLEX, SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT,
        };
        use windows_sys::Win32::System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe,
            PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
        };
        use windows_sys::Win32::System::Threading::{
            CreateEventW, GetCurrentProcess, OpenProcessToken, ResetEvent, WaitForSingleObject,
        };
        use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

        const MAX_PIPE_WORKERS: usize = 16;
        const CONNECTION_READ_TIMEOUT: Duration = Duration::from_secs(5);
        const ACCEPT_POLL_MS: u32 = 50;

        struct LocalMem(*mut c_void);
        impl Drop for LocalMem {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { LocalFree(self.0) };
                }
            }
        }

        struct WorkerGuard(Arc<AtomicUsize>);
        impl WorkerGuard {
            fn try_acquire(active: &Arc<AtomicUsize>) -> Option<Self> {
                let mut cur = active.load(Ordering::Acquire);
                loop {
                    if cur >= MAX_PIPE_WORKERS {
                        return None;
                    }
                    match active.compare_exchange_weak(
                        cur,
                        cur + 1,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    ) {
                        Ok(_) => return Some(Self(active.clone())),
                        Err(next) => cur = next,
                    }
                }
            }
        }
        impl Drop for WorkerGuard {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::AcqRel);
            }
        }

        fn current_user_dacl() -> Result<LocalMem> {
            let mut token_raw: HANDLE = null_mut();
            if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token_raw) } == 0 {
                bail!("OpenProcessToken failed");
            }
            let token = unsafe { OwnedHandle::from_raw_handle(token_raw) };
            let mut size = 0u32;
            unsafe {
                GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size);
            }
            if (size as usize) < std::mem::size_of::<TOKEN_USER>() || size > 65536 {
                bail!("GetTokenInformation size failed");
            }
            let mut buf = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
            if unsafe {
                GetTokenInformation(
                    token.as_raw_handle(),
                    TokenUser,
                    buf.as_mut_ptr().cast(),
                    size,
                    &mut size,
                )
            } == 0
            {
                bail!("GetTokenInformation failed");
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
            let sddl = wide(&format!("D:P(A;;GRGW;;;{sid})"));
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

        let wide_name = wide(&self.pipe_path);
        let dacl = current_user_dacl()?;
        let connect_event_raw = unsafe { CreateEventW(null_mut(), 1, 0, null_mut()) };
        if connect_event_raw.is_null() {
            bail!(
                "CreateEventW for LocalAccessServer failed: {}",
                std::io::Error::last_os_error()
            );
        }
        let connect_event = unsafe { OwnedHandle::from_raw_handle(connect_event_raw) };
        let active_workers = Arc::new(AtomicUsize::new(0));
        let mut first_instance = true;

        while !self.stop.load(Ordering::SeqCst) {
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: dacl.0,
                bInheritHandle: 0,
            };
            let open_mode = if first_instance {
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED
            } else {
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED
            };
            let handle = unsafe {
                CreateNamedPipeW(
                    wide_name.as_ptr(),
                    open_mode,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    MAX_PIPE_WORKERS as u32,
                    MAX_REPLY_BYTES as u32,
                    MAX_REQUEST_BYTES as u32,
                    100,
                    &sa,
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                bail!(
                    "CreateNamedPipeW({}) failed: {}",
                    self.pipe_path,
                    std::io::Error::last_os_error()
                );
            }
            first_instance = false;
            let pipe = unsafe { OwnedHandle::from_raw_handle(handle) };

            unsafe { ResetEvent(connect_event.as_raw_handle()) };
            let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
            overlapped.hEvent = connect_event.as_raw_handle();
            let connect_rc = unsafe { ConnectNamedPipe(pipe.as_raw_handle(), &mut overlapped) };
            let connected = if connect_rc != 0 {
                true
            } else {
                match unsafe { GetLastError() } {
                    ERROR_PIPE_CONNECTED => true,
                    ERROR_IO_PENDING => loop {
                        if self.stop.load(Ordering::SeqCst) {
                            let mut transferred = 0u32;
                            unsafe {
                                CancelIoEx(pipe.as_raw_handle(), &overlapped);
                                let _ = GetOverlappedResult(
                                    pipe.as_raw_handle(),
                                    &overlapped,
                                    &mut transferred,
                                    1,
                                );
                            }
                            break false;
                        }
                        match unsafe {
                            WaitForSingleObject(connect_event.as_raw_handle(), ACCEPT_POLL_MS)
                        } {
                            WAIT_OBJECT_0 => {
                                let mut transferred = 0u32;
                                break unsafe {
                                    GetOverlappedResult(
                                        pipe.as_raw_handle(),
                                        &overlapped,
                                        &mut transferred,
                                        0,
                                    ) != 0
                                };
                            }
                            WAIT_TIMEOUT => continue,
                            _ => {
                                let mut transferred = 0u32;
                                unsafe {
                                    CancelIoEx(pipe.as_raw_handle(), &overlapped);
                                    let _ = GetOverlappedResult(
                                        pipe.as_raw_handle(),
                                        &overlapped,
                                        &mut transferred,
                                        1,
                                    );
                                }
                                break false;
                            }
                        }
                    },
                    _ => false,
                }
            };
            if self.stop.load(Ordering::SeqCst) {
                if connected {
                    unsafe { DisconnectNamedPipe(pipe.as_raw_handle()) };
                }
                break;
            }
            if !connected {
                continue;
            }

            let Some(worker_guard) = WorkerGuard::try_acquire(&active_workers) else {
                unsafe { DisconnectNamedPipe(pipe.as_raw_handle()) };
                continue;
            };

            let state = self.state.clone();
            let stop = self.stop.clone();
            let pipe_path_for_wake = self.pipe_path.clone();
            std::thread::spawn(move || {
                let _guard = worker_guard;
                let deadline = Instant::now() + CONNECTION_READ_TIMEOUT;
                let mut len_buf = [0u8; 4];
                if read_exact_overlapped_with_deadline(
                    pipe.as_raw_handle(),
                    &mut len_buf,
                    deadline,
                )
                .is_ok()
                {
                    let len = u32::from_le_bytes(len_buf) as usize;
                    let reply = if (1..=MAX_REQUEST_BYTES).contains(&len) {
                        let mut req_bytes = vec![0u8; len];
                        if read_exact_overlapped_with_deadline(
                            pipe.as_raw_handle(),
                            &mut req_bytes,
                            deadline,
                        )
                        .is_ok()
                        {
                            match serde_json::from_slice::<WireRequest>(&req_bytes) {
                                Ok(req) => {
                                    let lock_deadline = Instant::now() + CONNECTION_READ_TIMEOUT;
                                    loop {
                                        if stop.load(Ordering::SeqCst) {
                                            break WireReply::err("Host is shutting down.");
                                        }
                                        match state.try_lock() {
                                            Ok(mut guard) => break guard.handle_request(req),
                                            Err(std::sync::TryLockError::Poisoned(_)) => {
                                                break WireReply::err("Host state lock poisoned.");
                                            }
                                            Err(std::sync::TryLockError::WouldBlock) => {
                                                if Instant::now() >= lock_deadline {
                                                    break WireReply::err(
                                                        "Host is busy handling another request.",
                                                    );
                                                }
                                                std::thread::sleep(Duration::from_millis(5));
                                            }
                                        }
                                    }
                                }
                                Err(err) => {
                                    WireReply::err(format!("Invalid JSON request: {err}"))
                                }
                            }
                        } else {
                            WireReply::err("Failed to read request body before deadline.")
                        }
                    } else {
                        WireReply::err("Invalid request frame length.")
                    };

                    let reply_bytes = match serde_json::to_vec(&reply) {
                        Ok(bytes) if bytes.len() <= MAX_REPLY_BYTES => bytes,
                        _ => serde_json::to_vec(&WireReply::err(
                            "Reply exceeded maximum frame size.",
                        ))
                        .unwrap_or_default(),
                    };
                    if !reply_bytes.is_empty() && reply_bytes.len() <= MAX_REPLY_BYTES {
                        let write_deadline = Instant::now() + CONNECTION_READ_TIMEOUT;
                        let header = (reply_bytes.len() as u32).to_le_bytes();
                        let _ = write_all_overlapped_with_deadline(
                            pipe.as_raw_handle(),
                            &header,
                            write_deadline,
                        );
                        let _ = write_all_overlapped_with_deadline(
                            pipe.as_raw_handle(),
                            &reply_bytes,
                            write_deadline,
                        );
                        unsafe { FlushFileBuffers(pipe.as_raw_handle()) };
                    }
                }

                unsafe { DisconnectNamedPipe(pipe.as_raw_handle()) };

                if stop.load(Ordering::SeqCst) {
                    // Wake the accept loop promptly if it is already waiting in ConnectNamedPipe.
                    let _ = OpenOptions::new()
                        .read(true)
                        .write(true)
                        .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS)
                        .open(&pipe_path_for_wake);
                }
            });
        }
        Ok(())
    }
}

/// Synchronous named pipe client for `piulink-host.exe` CLI and `PiuLink.Host.exe --exit`.
#[cfg(windows)]
pub struct LocalAccessClient;

#[cfg(windows)]
impl LocalAccessClient {
    pub fn send(pipe_name: &str, request: &WireRequest, timeout_ms: u32) -> Result<WireReply> {
        use std::fs::OpenOptions;
        use std::io::Write;
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use std::time::{Duration, Instant};
        use windows_sys::Win32::Storage::FileSystem::{
            SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT,
        };
        use windows_sys::Win32::System::Pipes::WaitNamedPipeW;

        let path = full_pipe_path(pipe_name);
        let wide_path = wide(&path);
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);

        let mut pipe = loop {
            match OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS)
                .open(&path)
            {
                Ok(file) => break file,
                Err(err) if matches!(err.raw_os_error(), Some(2 | 231)) => {
                    if Instant::now() >= deadline {
                        bail!("Timed out connecting to LocalAccess pipe {path}");
                    }
                    unsafe { WaitNamedPipeW(wide_path.as_ptr(), 100) };
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(err) => bail!("Failed to open LocalAccess pipe {path}: {err}"),
            }
        };

        let body = serde_json::to_vec(request)?;
        pipe.write_all(&(body.len() as u32).to_le_bytes())?;
        pipe.write_all(&body)?;
        pipe.flush()?;

        let mut len_buf = [0u8; 4];
        read_exact_with_deadline(pipe.as_raw_handle(), &mut len_buf, deadline)
            .map_err(|err| anyhow!("Timed out or failed reading LocalAccess reply length: {err}"))?;
        let len = u32::from_le_bytes(len_buf) as usize;
        if !(1..=MAX_REPLY_BYTES).contains(&len) {
            bail!("Invalid reply length {len}");
        }
        let mut resp_buf = vec![0u8; len];
        read_exact_with_deadline(pipe.as_raw_handle(), &mut resp_buf, deadline)
            .map_err(|err| anyhow!("Timed out or failed reading LocalAccess reply body: {err}"))?;
        let reply: WireReply = serde_json::from_slice(&resp_buf)?;
        Ok(reply)
    }
}

