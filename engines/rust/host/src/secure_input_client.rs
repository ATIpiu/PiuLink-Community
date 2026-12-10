#![cfg(windows)]

use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::{Mutex, OnceLock},
};

use windows::Win32::UI::Input::KeyboardAndMouse::INPUT;
use windows_sys::Win32::{
    Foundation::{
        LocalFree, ERROR_IO_PENDING, ERROR_SUCCESS, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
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
        Pipes::WaitNamedPipeW,
        Threading::{CreateEventW, WaitForSingleObject},
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
    },
};

use crate::secure_input_wire::{
    encode_batch, from_win32_input, MAX_BATCH_EVENTS, OP_SEND_SAS, OP_WAKE_DISPLAY, PIPE_PREFIX,
    REPLY_BYTES, STATUS_OK,
};

const CONNECT_WAIT_MS: u32 = 250;
const IO_TIMEOUT_MS: u32 = 500;

static CLIENT: OnceLock<Mutex<Client>> = OnceLock::new();

pub(crate) fn configure(stop_id: uuid::Uuid) {
    let _ = CLIENT.set(Mutex::new(Client::new(stop_id)));
}

pub(crate) fn configured() -> bool {
    CLIENT.get().is_some()
}

pub(crate) fn inject_winlogon(events: &[INPUT]) -> usize {
    inject_batch(events, true).unwrap_or(0)
}

pub(crate) fn inject_events(events: &[INPUT]) -> Option<usize> {
    inject_batch(events, false)
}

fn inject_batch(events: &[INPUT], winlogon_only: bool) -> Option<usize> {
    if events.is_empty() {
        return Some(0);
    }
    let client = CLIENT.get()?;
    let mut guard = client.lock().ok()?;
    let mut total_delivered = 0usize;
    for chunk in events.chunks(MAX_BATCH_EVENTS) {
        let mut wire = Vec::with_capacity(chunk.len());
        for input in chunk {
            wire.push(from_win32_input(input)?);
        }
        let payload = encode_batch(&wire, winlogon_only)?;
        let reply = guard.exchange(&payload).ok()?;
        if reply[0] != STATUS_OK {
            return None;
        }
        let delivered = usize::from(reply[1]);
        total_delivered += delivered;
        if delivered != chunk.len() {
            return Some(total_delivered);
        }
    }
    Some(total_delivered)
}

pub(crate) fn send_sas() -> bool {
    let Some(client) = CLIENT.get() else {
        return false;
    };
    let Ok(mut guard) = client.lock() else {
        return false;
    };
    matches!(guard.exchange(&[OP_SEND_SAS]), Ok([STATUS_OK, 1]))
}

pub(crate) fn wake_display() -> bool {
    let Some(client) = CLIENT.get() else {
        return false;
    };
    let Ok(mut guard) = client.lock() else {
        return false;
    };
    matches!(guard.exchange(&[OP_WAKE_DISPLAY]), Ok([STATUS_OK, 1]))
}

struct Client {
    name: Vec<u16>,
    pipe: Option<OwnedHandle>,
    sequence: u64,
}

impl Client {
    fn new(stop_id: uuid::Uuid) -> Self {
        Self {
            name: format!("{PIPE_PREFIX}{stop_id}")
                .encode_utf16()
                .chain(Some(0))
                .collect(),
            pipe: None,
            sequence: 0,
        }
    }

    fn connect(&mut self) -> io::Result<()> {
        if self.pipe.is_some() {
            return Ok(());
        }
        if unsafe { WaitNamedPipeW(self.name.as_ptr(), CONNECT_WAIT_MS) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let raw = unsafe {
            CreateFileW(
                self.name.as_ptr(),
                FILE_READ_DATA | FILE_WRITE_DATA | READ_CONTROL | SYNCHRONIZE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let pipe = unsafe { OwnedHandle::from_raw_handle(raw) };
        if !system_owned(&pipe) {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        self.pipe = Some(pipe);
        Ok(())
    }

    fn exchange(&mut self, request: &[u8]) -> io::Result<[u8; REPLY_BYTES]> {
        self.sequence = self.sequence.checked_add(1).ok_or_else(|| io::Error::other("input request counter exhausted"))?;
        let message = crate::secure_input_wire::sequenced(self.sequence, request);
        for attempt in 0..2 {
            self.connect()?;
            let result = self.exchange_connected(&message);
            if result.is_ok() || attempt == 1 || request.first() == Some(&crate::secure_input_wire::OP_INJECT_WINLOGON) {
                if result.is_err() {
                    self.pipe = None;
                }
                return result;
            }
            self.pipe = None;
        }
        Err(io::Error::from(io::ErrorKind::BrokenPipe))
    }

    fn exchange_connected(&self, request: &[u8]) -> io::Result<[u8; REPLY_BYTES]> {
        let pipe = self
            .pipe
            .as_ref()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?;
        let raw = pipe.as_raw_handle();
        let written = transfer(pipe, |op, bytes| unsafe {
            WriteFile(raw, request.as_ptr(), request.len() as u32, bytes, op)
        })?;
        if written as usize != request.len() {
            return Err(io::Error::from(io::ErrorKind::WriteZero));
        }
        let mut reply = [0u8; REPLY_BYTES];
        let mut received = 0;
        while received < reply.len() {
            let dst = &mut reply[received..];
            let read = transfer(pipe, |op, count| unsafe {
                ReadFile(raw, dst.as_mut_ptr(), dst.len() as u32, count, op)
            })?;
            if read == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }
            received += read as usize;
        }
        Ok(reply)
    }
}

fn transfer(
    pipe: &OwnedHandle,
    start: impl FnOnce(&mut OVERLAPPED, &mut u32) -> i32,
) -> io::Result<u32> {
    let raw = pipe.as_raw_handle();
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    let event = unsafe { OwnedHandle::from_raw_handle(event) };
    let mut operation = OVERLAPPED {
        hEvent: event.as_raw_handle(),
        ..Default::default()
    };
    let mut bytes = 0;
    if start(&mut operation, &mut bytes) != 0 {
        return Ok(bytes);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
        return Err(error);
    }
    unsafe {
        if WaitForSingleObject(event.as_raw_handle(), IO_TIMEOUT_MS) != WAIT_OBJECT_0 {
            CancelIoEx(raw, &operation);
            GetOverlappedResult(raw, &operation, &mut bytes, 1);
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        if GetOverlappedResult(raw, &operation, &mut bytes, 0) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(bytes)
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
