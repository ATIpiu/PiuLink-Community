use std::{ffi::OsStr, mem::size_of_val, path::Path, ptr::null};
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_SERVICE_DOES_NOT_EXIST},
    Storage::FileSystem::GetDriveTypeW,
    System::{Environment::ExpandEnvironmentStringsW, Services::*},
};

struct Service(SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

pub(super) fn present() -> bool {
    let manager = unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT) };
    if manager.is_null() {
        return true;
    }
    let manager = Service(manager);
    ["SunshineService", "sunshinesvc"]
        .into_iter()
        .any(|name| reserves_ports(&manager, name))
}

fn reserves_ports(manager: &Service, name: &str) -> bool {
    let name = super::wide(OsStr::new(name));
    let handle = unsafe {
        OpenServiceW(
            manager.0,
            name.as_ptr(),
            SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS,
        )
    };
    if handle.is_null() {
        return unsafe { GetLastError() } != ERROR_SERVICE_DOES_NOT_EXIST;
    }
    let service = Service(handle);
    let mut status = SERVICE_STATUS::default();
    if unsafe { QueryServiceStatus(service.0, &mut status) } == 0
        || status.dwCurrentState != SERVICE_STOPPED
    {
        return true;
    }

    // QueryServiceConfigW returns its strings inside a buffer limited to 8 KiB.
    let mut buffer = [0usize; 8192 / size_of_val(&0usize)];
    let config = buffer.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
    let mut needed = 0;
    if unsafe { QueryServiceConfigW(service.0, config, size_of_val(&buffer) as u32, &mut needed) }
        == 0
    {
        return true;
    }
    let config = unsafe { &*config };
    if config.dwStartType == SERVICE_DISABLED {
        return false;
    }
    if config.lpBinaryPathName.is_null() {
        return true;
    }
    let mut command = vec![0u16; 32768];
    let len = unsafe {
        ExpandEnvironmentStringsW(
            config.lpBinaryPathName,
            command.as_mut_ptr(),
            command.len() as u32,
        )
    } as usize;
    if len == 0 || len > command.len() {
        return true;
    }
    let command = String::from_utf16_lossy(&command[..len - 1]);
    let Some(path) = executable_path(&command) else {
        return true;
    };
    let path = Path::new(path);
    // Only treat a missing binary as stale if its drive is available. Do not open network paths as SYSTEM.
    let mut components = path.components();
    let local_drive = matches!(components.next(), Some(std::path::Component::Prefix(prefix))
        if matches!(prefix.kind(), std::path::Prefix::Disk(_)));
    if !local_drive || !path.is_absolute() {
        return true;
    }
    const DRIVE_FIXED: u32 = 3;
    let Some(root) = path.ancestors().last() else {
        return true;
    };
    let root = super::wide(root.as_os_str());
    (unsafe { GetDriveTypeW(root.as_ptr()) }) != DRIVE_FIXED
        || !matches!(path.try_exists(), Ok(false))
}

fn executable_path(command: &str) -> Option<&str> {
    let command = command.trim_start();
    if let Some(quoted) = command.strip_prefix('"') {
        return quoted.split_once('"').map(|(path, _)| path);
    }
    command
        .to_ascii_lowercase()
        .match_indices(".exe")
        .find_map(|(index, _)| {
            let end = index + 4;
            let suffix = &command[end..];
            (suffix.is_empty() || suffix.starts_with(char::is_whitespace))
                .then_some(&command[..end])
        })
}

#[cfg(test)]
mod tests {
    use super::executable_path;

    #[test]
    fn reads_the_service_executable_without_its_arguments() {
        assert_eq!(
            executable_path(r#""E:\UU\Sunshine\tools\sunshinesvc.exe" --start"#),
            Some(r"E:\UU\Sunshine\tools\sunshinesvc.exe")
        );
        assert_eq!(
            executable_path(r"C:\Program Files\Sunshine\sunshinesvc.EXE --start"),
            Some(r"C:\Program Files\Sunshine\sunshinesvc.EXE")
        );
        assert_eq!(executable_path(r#""E:\no closing quote.exe"#), None);
    }
}
