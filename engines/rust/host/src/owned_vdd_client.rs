use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        LocalFree, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_SUCCESS, INVALID_HANDLE_VALUE,
        WAIT_OBJECT_0,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Status = 0,
    Enable = 1,
    Disable = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Absent,
    Disabled,
    Started,
    Unhealthy,
}

const DEFAULT_IO_TIMEOUT_MS: u32 = 3_000;
const ENABLE_IO_TIMEOUT_MS: u32 = 15_000;
const DEFAULT_WAIT_PIPE_MS: u32 = 1_200;
const ENABLE_WAIT_PIPE_MS: u32 = 5_000;

fn io_timeout_ms(action: Action) -> u32 {
    match action {
        Action::Enable => ENABLE_IO_TIMEOUT_MS,
        Action::Status | Action::Disable => DEFAULT_IO_TIMEOUT_MS,
    }
}

fn wait_pipe_timeout_ms(action: Action) -> u32 {
    match action {
        Action::Enable => ENABLE_WAIT_PIPE_MS,
        Action::Status | Action::Disable => DEFAULT_WAIT_PIPE_MS,
    }
}

impl State {
    pub(crate) fn available(self) -> bool {
        matches!(self, Self::Disabled | Self::Started)
    }

    pub(crate) fn enabled(self) -> bool {
        self == Self::Started
    }

    fn parse(reply: [u8; 2]) -> io::Result<Self> {
        match reply {
            [0, 0] => Ok(Self::Absent),
            [0, 1] => Ok(Self::Disabled),
            [0, 2] => Ok(Self::Started),
            [0, 3] => Ok(Self::Unhealthy),
            [1, 1] => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "owned virtual display broker is busy rebuilding the driver",
            )),
            _ => Err(io::Error::other(
                "owned virtual display command was rejected",
            )),
        }
    }
}

pub(crate) struct Client {
    name: Vec<u16>,
    transaction: Mutex<()>,
}

impl Client {
    pub(crate) fn new(stop_id: uuid::Uuid) -> Self {
        Self {
            name: format!(r"\\.\pipe\PiuLinkOwnedDisplay-{stop_id}")
                .encode_utf16()
                .chain(Some(0))
                .collect(),
            transaction: Mutex::new(()),
        }
    }

    pub(crate) fn request(&self, action: Action) -> io::Result<State> {
        let _transaction = self
            .transaction
            .lock()
            .map_err(|_| io::Error::other("owned virtual display transaction failed"))?;
        let initial = match retry_busy_action(action, || self.exchange(action)) {
            Err(error)
                if action == Action::Status
                    && error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) =>
            {
                return Ok(State::Absent)
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock && action == Action::Enable => {
                // Broker is already executing an Enable/rebuild; wait for the target state.
                State::Disabled
            }
            result => result?,
        };
        let target = match action {
            Action::Status => return Ok(initial),
            Action::Enable => State::Started,
            Action::Disable => State::Disabled,
        };
        wait_for_target_state(
            initial,
            target,
            Duration::from_secs(5),
            Duration::from_millis(120),
            || self.exchange(Action::Status),
        )
    }

    fn exchange(&self, action: Action) -> io::Result<State> {
        if unsafe { WaitNamedPipeW(self.name.as_ptr(), wait_pipe_timeout_ms(action)) } == 0 {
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
        let timeout_ms = io_timeout_ms(action);
        let command = [action as u8];
        if transfer(&pipe, timeout_ms, |op, bytes| unsafe {
            WriteFile(raw, command.as_ptr(), 1, bytes, op)
        })? != 1
        {
            return Err(io::Error::from(io::ErrorKind::WriteZero));
        }

        let mut reply = [0u8; 2];
        let mut received = 0;
        while received < reply.len() {
            let bytes = &mut reply[received..];
            let read = transfer(&pipe, timeout_ms, |op, count| unsafe {
                ReadFile(raw, bytes.as_mut_ptr(), bytes.len() as u32, count, op)
            })?;
            if read == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }
            received += read as usize;
        }
        State::parse(reply)
    }
}

fn retry_busy_action(action: Action, mut exchange: impl FnMut() -> io::Result<State>) -> io::Result<State> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match exchange() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock
                && action != Action::Enable && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(120));
            }
            result => return result,
        }
    }
}

fn wait_for_target_state(
    initial: State,
    target: State,
    timeout: Duration,
    poll_interval: Duration,
    mut poll_status: impl FnMut() -> io::Result<State>,
) -> io::Result<State> {
    let deadline = Instant::now() + timeout;
    let mut state = initial;
    loop {
        if state == target {
            return Ok(state);
        }
        if state == State::Unhealthy {
            return Err(io::Error::other(
                "owned virtual display is unhealthy (driver failed to start or rebuild)",
            ));
        }
        if state == State::Absent || Instant::now() >= deadline {
            return Err(io::Error::other(
                "Windows did not confirm the owned virtual display state",
            ));
        }
        thread::sleep(poll_interval);
        state = match poll_status() {
            Ok(next) => next,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(error);
                }
                continue;
            }
            Err(error) => return Err(error),
        };
    }
}

fn transfer(
    pipe: &OwnedHandle,
    timeout_ms: u32,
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
        if WaitForSingleObject(event.as_raw_handle(), timeout_ms) != WAIT_OBJECT_0 {
            // The I/O must finish or be cancelled before releasing its buffer and OVERLAPPED.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_status_and_disable_retry_the_original_operation() {
        for action in [Action::Disable, Action::Status] {
            let mut calls = 0;
            let state = retry_busy_action(action, || {
                calls += 1;
                if calls == 1 { Err(io::ErrorKind::WouldBlock.into()) } else { Ok(State::Disabled) }
            }).unwrap();
            assert_eq!(state, State::Disabled);
            assert_eq!(calls, 2);
        }
    }

    #[test]
    fn accepts_only_the_fixed_broker_states() {
        assert_eq!(State::parse([0, 0]).unwrap(), State::Absent);
        assert!(State::parse([0, 1]).unwrap().available());
        assert!(State::parse([0, 2]).unwrap().enabled());
        assert!(!State::parse([0, 3]).unwrap().available());
        assert_eq!(
            State::parse([1, 1]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(State::parse([1, 0]).is_err());
        assert!(State::parse([0, 4]).is_err());
    }

    #[test]
    fn enable_uses_extended_timeout_and_unhealthy_fails_fast() {
        assert_eq!(io_timeout_ms(Action::Enable), ENABLE_IO_TIMEOUT_MS);
        assert_eq!(io_timeout_ms(Action::Status), DEFAULT_IO_TIMEOUT_MS);
        assert_eq!(io_timeout_ms(Action::Disable), DEFAULT_IO_TIMEOUT_MS);

        let mut polls = 0usize;
        let err = wait_for_target_state(
            State::Unhealthy,
            State::Started,
            Duration::from_secs(5),
            Duration::from_millis(1),
            || {
                polls += 1;
                Ok(State::Unhealthy)
            },
        )
        .unwrap_err();
        assert_eq!(polls, 0, "State::Unhealthy must fail fast without waiting");
        assert!(err.to_string().contains("unhealthy"));

        // Busy/rebuilding polls retry until Started arrives.
        let mut seq = 0usize;
        let settled = wait_for_target_state(
            State::Disabled,
            State::Started,
            Duration::from_secs(2),
            Duration::from_millis(1),
            || {
                seq += 1;
                match seq {
                    1 => Err(io::Error::new(io::ErrorKind::WouldBlock, "rebuilding")),
                    _ => Ok(State::Started),
                }
            },
        )
        .unwrap();
        assert_eq!(settled, State::Started);
        assert_eq!(seq, 2);
    }
}
