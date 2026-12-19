#![cfg(windows)]

use anyhow::{ensure, Context, Result};
use std::{
    fs::File,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicU32, Ordering},
        OnceLock,
    },
};

use windows_sys::Win32::{
    Foundation::{
        GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_PIPE_NOT_CONNECTED,
        ERROR_SUCCESS, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::{
        Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
        IsWellKnownSid, WinLocalSystemSid, OWNER_SECURITY_INFORMATION,
    },
    Storage::FileSystem::{
        CreateFileW, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, FILE_READ_DATA, FILE_WRITE_DATA,
        OPEN_EXISTING, READ_CONTROL, SYNCHRONIZE,
    },
    System::{
        Pipes::{CreatePipe, WaitNamedPipeW},
        Threading::{CreateEventW, ResetEvent, WaitForSingleObject},
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
    },
};

use crate::secure_capture_wire::{
    validate_request, CaptureSpawnRequest, CAPTURE_PIPE_PREFIX, CAPTURE_STATUS_OK,
};

const CONNECT_WAIT_MS: u32 = 500;
const KILL_SIGNAL_TIMEOUT_MS: u32 = 250;
const TEARDOWN_WAIT_TIMEOUT_MS: u32 = 2_500;
static CAPTURE_BROKER_ID: OnceLock<uuid::Uuid> = OnceLock::new();
static NEXT_BROKER_PID: AtomicU32 = AtomicU32::new(1);

pub(crate) fn configure(stop_id: uuid::Uuid) {
    let _ = CAPTURE_BROKER_ID.set(stop_id);
}

pub(crate) fn configured() -> bool {
    CAPTURE_BROKER_ID.get().is_some()
}

fn create_event() -> io::Result<OwnedHandle> {
    let raw = unsafe { CreateEventW(null(), 1, 0, null()) };
    if raw.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }
}

fn wait_overlapped(
    pipe: &OwnedHandle,
    io_event: &OwnedHandle,
    operation: &mut OVERLAPPED,
    timeout_ms: u32,
) -> io::Result<u32> {
    let wait = unsafe { WaitForSingleObject(io_event.as_raw_handle(), timeout_ms) };
    if wait != WAIT_OBJECT_0 {
        unsafe {
            CancelIoEx(pipe.as_raw_handle(), operation);
            let mut discarded = 0;
            GetOverlappedResult(pipe.as_raw_handle(), operation, &mut discarded, 1);
        }
        return Err(io::Error::from(if wait == WAIT_TIMEOUT {
            io::ErrorKind::TimedOut
        } else {
            io::ErrorKind::BrokenPipe
        }));
    }
    let mut bytes = 0;
    if unsafe { GetOverlappedResult(pipe.as_raw_handle(), operation, &mut bytes, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes)
}

fn write_all_overlapped(
    pipe: &OwnedHandle,
    io_event: &OwnedHandle,
    mut data: &[u8],
    timeout_ms: u32,
) -> io::Result<()> {
    while !data.is_empty() {
        unsafe { ResetEvent(io_event.as_raw_handle()) };
        let mut operation = OVERLAPPED {
            hEvent: io_event.as_raw_handle(),
            ..Default::default()
        };
        let mut written = 0;
        let ok = unsafe {
            WriteFile(
                pipe.as_raw_handle(),
                data.as_ptr(),
                data.len() as u32,
                &mut written,
                &mut operation,
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            if code != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(code as i32));
            }
            written = wait_overlapped(pipe, io_event, &mut operation, timeout_ms)?;
        }
        if written == 0 {
            return Err(io::Error::from(io::ErrorKind::WriteZero));
        }
        data = &data[written as usize..];
    }
    Ok(())
}

fn read_exact_overlapped(
    pipe: &OwnedHandle,
    io_event: &OwnedHandle,
    mut buf: &mut [u8],
    timeout_ms: u32,
) -> io::Result<()> {
    while !buf.is_empty() {
        unsafe { ResetEvent(io_event.as_raw_handle()) };
        let mut operation = OVERLAPPED {
            hEvent: io_event.as_raw_handle(),
            ..Default::default()
        };
        let mut read = 0;
        let ok = unsafe {
            ReadFile(
                pipe.as_raw_handle(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut read,
                &mut operation,
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            if code != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(code as i32));
            }
            read = wait_overlapped(pipe, io_event, &mut operation, timeout_ms)?;
        }
        if read == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        buf = &mut buf[read as usize..];
    }
    Ok(())
}

fn wait_pipe_eof_overlapped(pipe: &OwnedHandle, timeout_ms: u32) {
    let Ok(io_event) = create_event() else {
        return;
    };
    let mut byte = [0u8; 1];
    unsafe { ResetEvent(io_event.as_raw_handle()) };
    let mut operation = OVERLAPPED {
        hEvent: io_event.as_raw_handle(),
        ..Default::default()
    };
    let mut read = 0;
    let ok = unsafe {
        ReadFile(
            pipe.as_raw_handle(),
            byte.as_mut_ptr(),
            1,
            &mut read,
            &mut operation,
        )
    };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        if code == ERROR_BROKEN_PIPE || code == ERROR_PIPE_NOT_CONNECTED {
            return;
        }
        if code == ERROR_IO_PENDING {
            let _ = wait_overlapped(pipe, &io_event, &mut operation, timeout_ms);
        }
    }
}

pub(crate) struct BrokeredProcess {
    pub stdin: Option<File>,
    pub stdout: Option<File>,
    pub stderr: Option<File>,
    control_pipe: Option<OwnedHandle>,
    kill_sent: bool,
    pid: u32,
}

impl BrokeredProcess {
    pub(crate) fn id(&self) -> u32 {
        self.pid
    }

    pub(crate) fn kill(&mut self) -> io::Result<()> {
        drop(self.stdin.take());
        if !self.kill_sent {
            self.kill_sent = true;
            if let Some(pipe) = &self.control_pipe {
                if let Ok(io_event) = create_event() {
                    let _ = write_all_overlapped(pipe, &io_event, &[0u8], KILL_SIGNAL_TIMEOUT_MS);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn wait(&mut self) -> io::Result<()> {
        let _ = self.kill();
        if let Some(pipe) = self.control_pipe.take() {
            wait_pipe_eof_overlapped(&pipe, TEARDOWN_WAIT_TIMEOUT_MS);
        }
        Ok(())
    }
}

impl Drop for BrokeredProcess {
    fn drop(&mut self) {
        let _ = self.kill();
        let _ = self.wait();
    }
}

fn anonymous_pipe() -> io::Result<(File, File)> {
    let mut read_raw = null_mut();
    let mut write_raw = null_mut();
    if unsafe { CreatePipe(&mut read_raw, &mut write_raw, null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe { Ok((File::from_raw_handle(read_raw), File::from_raw_handle(write_raw))) }
}

fn system_owned(pipe: &OwnedHandle) -> bool {
    unsafe {
        let mut owner = null_mut();
        let mut descriptor = null_mut();
        let result = GetSecurityInfo(
            pipe.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        );
        let verified = result == ERROR_SUCCESS
            && !owner.is_null()
            && IsWellKnownSid(owner, WinLocalSystemSid) != 0;
        if !descriptor.is_null() {
            LocalFree(descriptor);
        }
        verified
    }
}

fn connect_pipe(id: uuid::Uuid) -> io::Result<OwnedHandle> {
    let name: Vec<u16> = format!("{CAPTURE_PIPE_PREFIX}{id}")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut pipe_handle = None;
    for attempt in 0..5 {
        let _ = unsafe { WaitNamedPipeW(name.as_ptr(), CONNECT_WAIT_MS) };
        let raw = unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_READ_DATA | FILE_WRITE_DATA | READ_CONTROL | SYNCHRONIZE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                null_mut(),
            )
        };
        if raw != INVALID_HANDLE_VALUE {
            pipe_handle = Some(unsafe { OwnedHandle::from_raw_handle(raw) });
            break;
        }
        let err = io::Error::last_os_error();
        if attempt == 4 {
            return Err(err);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let handle = pipe_handle.unwrap();
    if !system_owned(&handle) {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    Ok(handle)
}

pub(crate) fn spawn(args: &[String], env: &[(&str, &str)]) -> Result<BrokeredProcess> {
    let id = *CAPTURE_BROKER_ID
        .get()
        .context("secure capture broker is unavailable")?;
    let (stdin_read, stdin_write) = anonymous_pipe().context("creating brokered stdin pipe")?;
    let (stdout_read, stdout_write) = anonymous_pipe().context("creating brokered stdout pipe")?;
    let (stderr_read, stderr_write) = anonymous_pipe().context("creating brokered stderr pipe")?;

    let req = CaptureSpawnRequest {
        stdin_read: stdin_read.as_raw_handle() as usize as u64,
        stdout_write: stdout_write.as_raw_handle() as usize as u64,
        stderr_write: stderr_write.as_raw_handle() as usize as u64,
        args: args.to_vec(),
        env: env
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
    };
    ensure!(validate_request(&req), "invalid brokered capture request");

    let mut payload = serde_json::to_vec(&req)?;
    payload.push(b'\n');
    let control = connect_pipe(id).context("connecting to secure capture broker")?;
    let io_event = create_event().context("creating brokered capture pipe event")?;
    write_all_overlapped(&control, &io_event, &payload, 2_000)
        .context("sending brokered capture request")?;
    let mut reply = [0u8; 2];
    read_exact_overlapped(&control, &io_event, &mut reply, 5_000)
        .context("reading brokered capture reply")?;
    if reply[0] != CAPTURE_STATUS_OK {
        return Err(io::Error::other("broker declined capture launch").into());
    }

    // Drop our local copies of the child's pipe ends so reads hit EOF on child exit.
    drop(stdin_read);
    drop(stdout_write);
    drop(stderr_write);

    Ok(BrokeredProcess {
        stdin: Some(stdin_write),
        stdout: Some(stdout_read),
        stderr: Some(stderr_read),
        control_pipe: Some(control),
        kill_sent: false,
        pid: 0x8000_0000 | NEXT_BROKER_PID.fetch_add(1, Ordering::Relaxed),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{atomic::AtomicBool, Arc};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::{
        Storage::FileSystem::{PIPE_ACCESS_DUPLEX, FILE_FLAG_FIRST_PIPE_INSTANCE},
        System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
        },
    };

    #[test]
    fn brokered_process_wait_synchronizes_with_broker_teardown() {
        let pipe_name: Vec<u16> = format!(r"\\.\pipe\PiuLinkBrokerWaitTest-{}", uuid::Uuid::new_v4())
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let server_raw = unsafe {
            CreateNamedPipeW(
                pipe_name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                64,
                64,
                1_000,
                null(),
            )
        };
        assert_ne!(server_raw, INVALID_HANDLE_VALUE);
        let server = unsafe { OwnedHandle::from_raw_handle(server_raw) };

        let client_raw = unsafe {
            CreateFileW(
                pipe_name.as_ptr(),
                FILE_READ_DATA | FILE_WRITE_DATA | SYNCHRONIZE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                null_mut(),
            )
        };
        assert_ne!(client_raw, INVALID_HANDLE_VALUE);
        let client = unsafe { OwnedHandle::from_raw_handle(client_raw) };

        let _ = unsafe { ConnectNamedPipe(server.as_raw_handle(), null_mut()) };
        let teardown_completed = Arc::new(AtomicBool::new(false));
        let server_flag = teardown_completed.clone();

        let broker_thread = std::thread::spawn(move || {
            let io_event = create_event().unwrap();
            let mut stop_byte = [0u8; 1];
            read_exact_overlapped(&server, &io_event, &mut stop_byte, 1_000).unwrap();
            assert_eq!(stop_byte, [0u8]);
            // Simulate TerminateJobObject + WaitForSingleObject before DisconnectNamedPipe.
            std::thread::sleep(Duration::from_millis(60));
            server_flag.store(true, Ordering::Release);
            unsafe { DisconnectNamedPipe(server.as_raw_handle()) };
        });

        let mut proc = BrokeredProcess {
            stdin: None,
            stdout: None,
            stderr: None,
            control_pipe: Some(client),
            kill_sent: false,
            pid: 0x8000_0001,
        };
        let started = Instant::now();
        proc.kill().unwrap();
        proc.wait().unwrap();
        assert!(
            teardown_completed.load(Ordering::Acquire),
            "BrokeredProcess::wait() returned before broker finished child teardown"
        );
        assert!(started.elapsed() >= Duration::from_millis(45));
        broker_thread.join().unwrap();
    }
}
