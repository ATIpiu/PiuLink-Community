use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::OsStr,
    fs::{File, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    sync::Mutex,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows_sys::Win32::{
    Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
    Storage::FileSystem::FILE_SHARE_READ,
    System::Threading::{GetExitCodeProcess, TerminateProcess, WaitForSingleObject},
    UI::{
        Shell::{
            ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
            SHELLEXECUTEINFOW,
        },
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

const INSTALLER_SHA256: &str = include_str!("../vigembus-installer.sha256");
const INSTALLER_LENGTH: u64 = 6_288_904;
const INSTALLER_TIMEOUT_MS: u32 = 180_000;
static INSTALLING: Mutex<()> = Mutex::new(());

fn wait_for_process_with_timeout(
    process: windows_sys::Win32::Foundation::HANDLE,
    timeout_ms: u32,
) -> Result<i32, InstallerError> {
    let wait = unsafe { WaitForSingleObject(process, timeout_ms) };
    if wait == WAIT_TIMEOUT {
        unsafe {
            let _ = TerminateProcess(process, 1);
        }
        return Err(InstallerError::Wait(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("ViGEmBus installer timed out after {timeout_ms} ms"),
        )));
    }
    if wait != WAIT_OBJECT_0 {
        return Err(InstallerError::Wait(io::Error::last_os_error()));
    }
    let mut code = 0;
    if unsafe { GetExitCodeProcess(process, &mut code) } == 0 {
        return Err(InstallerError::Wait(io::Error::last_os_error()));
    }
    Ok(code as i32)
}

pub fn install() -> Value {
    let Ok(_lock) = INSTALLING.try_lock() else {
        return json!({"status":false,"error":"ViGEmBus installation is already running"});
    };
    let executable = match env::current_exe() {
        Ok(executable) => executable,
        Err(error) => {
            return json!({"status":false,"error":format!("Cannot locate installer: {error}")})
        }
    };
    let path = executable
        .with_file_name("scripts")
        .join("vigembus_installer.exe");
    match open_installer(&path) {
        // Keep the verified file open without write/delete sharing while Windows runs it.
        Ok(_verified) => installer_response(run_installer(&path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            json!({"status":false,"error":"ViGEmBus installer not found"})
        }
        Err(error) => {
            json!({"status":false,"error":format!("ViGEmBus installer failed verification: {error}")})
        }
    }
}

fn open_installer(path: &Path) -> io::Result<File> {
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != INSTALLER_LENGTH {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected file size",
        ));
    }
    let mut digest = Sha256::new();
    io::copy(&mut file, &mut digest)?;
    if hex::encode(digest.finalize()) != INSTALLER_SHA256.trim() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected SHA-256",
        ));
    }
    Ok(file)
}

#[derive(Debug)]
enum InstallerError {
    Launch(windows_core::Error),
    Wait(io::Error),
}

fn installer_response(result: Result<i32, InstallerError>) -> Value {
    match result {
        Ok(0) => json!({"status":true,"exit_code":0}),
        Ok(code @ (1641 | 3010)) => {
            json!({"status":true,"exit_code":code,"reboot_required":true})
        }
        Ok(code) => {
            json!({"status":false,"exit_code":code,"error":format!("Installer exited with code {code}")})
        }
        Err(InstallerError::Launch(error)) => {
            json!({"status":false,"error":format!("Failed to start installer: {error}")})
        }
        Err(InstallerError::Wait(error)) => {
            json!({"status":false,"error":format!("Installer failed: {error}")})
        }
    }
}

fn run_installer(path: &Path) -> Result<i32, InstallerError> {
    let wide = |value: &OsStr| {
        value
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>()
    };
    let executable = wide(path.as_os_str());
    let verb = wide(OsStr::new("runas"));
    let arguments = wide(OsStr::new("/quiet /norestart"));
    let working_dir = wide(path.parent().unwrap_or(path).as_os_str());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: verb.as_ptr(),
        lpFile: executable.as_ptr(),
        lpParameters: arguments.as_ptr(),
        lpDirectory: working_dir.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
            .ok()
            .map_err(InstallerError::Launch)?;
        let launched = ShellExecuteExW(&mut info);
        let launch_error = (launched == 0).then(windows_core::Error::from_thread);
        CoUninitialize();
        if let Some(error) = launch_error {
            return Err(InstallerError::Launch(error));
        }
        if info.hProcess.is_null() {
            return Err(InstallerError::Wait(io::Error::other(
                "missing process handle",
            )));
        }
        let process = OwnedHandle::from_raw_handle(info.hProcess);
        wait_for_process_with_timeout(process.as_raw_handle(), INSTALLER_TIMEOUT_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_responses_preserve_the_outcome() {
        assert_eq!(
            installer_response(Ok(0)),
            json!({"status":true,"exit_code":0})
        );
        for code in [1641, 3010] {
            assert_eq!(
                installer_response(Ok(code)),
                json!({"status":true,"exit_code":code,"reboot_required":true})
            );
        }
        for code in [-1, 1603] {
            assert_eq!(
                installer_response(Ok(code)),
                json!({
                    "status":false,"exit_code":code,"error":format!("Installer exited with code {code}")
                })
            );
        }
        let launch = installer_response(Err(InstallerError::Launch(
            windows_core::Error::from_hresult(windows_core::HRESULT(0x800704c7u32 as i32)),
        )));
        assert_eq!(launch["status"], false);
        assert!(launch["error"]
            .as_str()
            .unwrap()
            .starts_with("Failed to start installer"));
        let wait = installer_response(Err(InstallerError::Wait(io::Error::other(
            "test wait error",
        ))));
        assert_eq!(
            wait,
            json!({"status":false,"error":"Installer failed: test wait error"})
        );
    }

    #[test]
    fn duplicate_install_is_rejected_while_the_installer_is_running() {
        let _lock = INSTALLING.lock().unwrap();
        assert_eq!(
            install(),
            json!({"status":false,"error":"ViGEmBus installation is already running"})
        );
    }

    #[test]
    #[ignore = "requires the pinned signed ViGEmBus installer file"]
    fn verified_installer_disallows_concurrent_writes() {
        let source = env::var_os("PIULINK_TEST_VIGEM_INSTALLER").unwrap();
        let directory = tempfile::tempdir().unwrap();
        let staged = directory.path().join("vigembus_installer.exe");
        std::fs::copy(source, &staged).unwrap();
        let verified = open_installer(&staged).unwrap();
        assert!(OpenOptions::new().write(true).open(&staged).is_err());
        assert!(std::fs::remove_file(&staged).is_err());
        drop(verified);
        assert!(OpenOptions::new().write(true).open(&staged).is_ok());
    }

    #[test]
    fn wait_for_process_with_timeout_terminates_stalled_installer() {
        use std::os::windows::process::CommandExt;
        use std::process::Command;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let system32 = env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"))
            .join("System32");

        let mut fast = Command::new(system32.join("cmd.exe"))
            .args(["/d", "/c", "exit", "0"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let fast_res = wait_for_process_with_timeout(fast.as_raw_handle() as _, 5_000);
        let _ = fast.wait();
        assert_eq!(fast_res.unwrap(), 0);

        let mut stalled = Command::new(system32.join("PING.EXE"))
            .args(["-n", "15", "127.0.0.1"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let err = wait_for_process_with_timeout(stalled.as_raw_handle() as _, 50).unwrap_err();
        let _ = stalled.wait();
        match err {
            InstallerError::Wait(io_err) => assert_eq!(io_err.kind(), io::ErrorKind::TimedOut),
            other => panic!("expected InstallerError::Wait(TimedOut), got {other:?}"),
        }
    }
}
