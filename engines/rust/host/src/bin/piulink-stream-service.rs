#[cfg(not(windows))]
fn main() {
    eprintln!("piulink-stream-service is only used by the Windows Host backend.");
    std::process::exit(1);
}

#[cfg(windows)]
use std::{
    ffi::{OsStr, OsString},
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering},
    thread,
    time::Duration,
};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::*,
    Security::{
        Authorization::*, CheckTokenMembership, CreateWellKnownSid, DuplicateTokenEx,
        GetSecurityDescriptorDacl, ImpersonateLoggedOnUser, RevertToSelf, SecurityImpersonation,
        SetTokenInformation, TokenPrimary, TokenSessionId, TokenUIAccess,
        WinBuiltinAdministratorsSid, WinLocalSystemSid, ACL, DACL_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
        TOKEN_QUERY,
    },
    Storage::FileSystem::{
        CreateDirectoryW, CreateFileW, FileDispositionInfo, GetFileInformationByHandle,
        MoveFileExW, SetFileInformationByHandle, WriteFile, BY_HANDLE_FILE_INFORMATION,
        CREATE_ALWAYS, DELETE, FILE_APPEND_DATA, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, MOVEFILE_REPLACE_EXISTING,
        OPEN_ALWAYS, OPEN_EXISTING, SYNCHRONIZE,
    },
    System::{
        Diagnostics::Debug::{
            SetUnhandledExceptionFilter, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
        },
        Environment::*,
        JobObjects::*,
        LibraryLoader::GetModuleHandleW,
        RemoteDesktop::*,
        Services::*,
        SystemInformation::GetSystemTimeAsFileTime,
        Threading::*,
    },
};

#[cfg(windows)]
#[path = "../owned_vdd_broker.rs"]
mod owned_vdd_broker;
#[cfg(windows)]
use owned_vdd_broker::{OwnedDisplayBroker, OwnedDisplayPipe};
#[cfg(windows)]
#[path = "../secure_input_wire.rs"]
mod secure_input_wire;
#[cfg(windows)]
#[path = "../secure_input_broker.rs"]
mod secure_input_broker;
#[cfg(windows)]
#[path = "../secure_capture_wire.rs"]
mod secure_capture_wire;
#[cfg(windows)]
#[path = "../secure_capture_broker.rs"]
mod secure_capture_broker;
#[cfg(windows)]
#[path = "../service_sunshine_conflict.rs"]
mod sunshine_conflict;

#[cfg(windows)]
static STOP: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static ALLOW_SINGLE_ACTIVE_WTS: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
fn session_has_user_token(session_id: u32) -> bool {
    let mut raw = null_mut();
    if unsafe { WTSQueryUserToken(session_id, &mut raw) } == 0 || raw.is_null() {
        return false;
    }
    unsafe {
        CloseHandle(raw);
    }
    true
}

#[cfg(windows)]
fn select_session_with_console_probe(
    console: u32,
    allow_single_active_wts: bool,
    console_has_user: impl FnOnce(u32) -> bool,
    fallback: impl FnOnce() -> Option<u32>,
) -> Option<u32> {
    match console {
        0 => None,
        u32::MAX if allow_single_active_wts => fallback(),
        u32::MAX => None,
        attached if allow_single_active_wts && !console_has_user(attached) => {
            fallback().or(Some(attached))
        }
        attached => Some(attached),
    }
}

#[cfg(windows)]
fn select_session(
    console: u32,
    allow_single_active_wts: bool,
    fallback: impl FnOnce() -> Option<u32>,
) -> Option<u32> {
    select_session_with_console_probe(console, allow_single_active_wts, |_| true, fallback)
}

#[cfg(windows)]
fn unique_active_session(sessions: &[WTS_SESSION_INFOW]) -> Option<u32> {
    let mut active = sessions.iter().filter(|session| {
        session.State == WTSActive && session.SessionId != 0 && session.SessionId != u32::MAX
    });
    let candidate = active.next()?;
    active.next().is_none().then_some(candidate.SessionId)
}

#[cfg(windows)]
fn enumerate_active_session() -> Option<u32> {
    let mut sessions = null_mut();
    let mut count = 0;
    let enumerated = unsafe {
        WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut sessions, &mut count)
    };
    if enumerated == 0 || sessions.is_null() {
        return None;
    }
    // WTS owns the array until WTSFreeMemory. Selection only copies a session ID.
    let selected =
        unique_active_session(unsafe { std::slice::from_raw_parts(sessions, count as usize) });
    unsafe { WTSFreeMemory(sessions.cast()) };
    selected
}

#[cfg(windows)]
fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}
#[cfg(windows)]
fn checked(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
#[cfg(windows)]
struct Environment(*mut std::ffi::c_void);
#[cfg(windows)]
impl Drop for Environment {
    fn drop(&mut self) {
        unsafe {
            DestroyEnvironmentBlock(self.0);
        }
    }
}

#[cfg(windows)]
static CRASH_LOG_HANDLE: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(null_mut());
#[cfg(windows)]
static MODULE_BASE: AtomicUsize = AtomicUsize::new(0);

#[cfg(windows)]
fn init_crash_log() {
    let base = unsafe { GetModuleHandleW(null()) } as usize;
    MODULE_BASE.store(base, Ordering::Release);
    let program_data = std::env::var_os("ProgramData")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\ProgramData"));
    let dir = program_data.join("PiuLink");
    if ensure_programdata_piulink_dir(&program_data, &dir).is_err() {
        return;
    }
    let path = dir.join("service-crash.log");
    let sddl = is_system_or_elevated_admin().then_some(ADMIN_SYSTEM_FILE_SDDL);
    if let Ok(file) = open_regular_file_no_reparse_with_sddl(
        &path,
        FILE_APPEND_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        OPEN_ALWAYS,
        sddl,
    ) {
        use std::os::windows::io::IntoRawHandle;
        let raw = file.into_raw_handle();
        let prev = CRASH_LOG_HANDLE.swap(raw, Ordering::AcqRel);
        if !prev.is_null() {
            unsafe { CloseHandle(prev) };
        }
    }
}

#[cfg(windows)]
struct StackBuf {
    buf: [u8; 512],
    len: usize,
}

#[cfg(windows)]
impl StackBuf {
    const fn new() -> Self {
        Self {
            buf: [0u8; 512],
            len: 0,
        }
    }

    fn push_bytes(&mut self, bytes: &[u8]) {
        let avail = self.buf.len().saturating_sub(self.len);
        let n = bytes.len().min(avail);
        self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
    }

    fn push_dec(&mut self, mut value: u64) {
        let mut tmp = [0u8; 20];
        let mut i = tmp.len();
        if value == 0 {
            self.push_bytes(b"0");
            return;
        }
        while value > 0 {
            i -= 1;
            tmp[i] = b'0' + (value % 10) as u8;
            value /= 10;
        }
        self.push_bytes(&tmp[i..]);
    }

    fn push_hex(&mut self, value: u64, min_digits: usize) {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let mut tmp = [b'0'; 16];
        let mut v = value;
        for i in (0..16).rev() {
            tmp[i] = HEX[(v & 0xF) as usize];
            v >>= 4;
        }
        let mut start = 0;
        while start + min_digits < 16 && tmp[start] == b'0' {
            start += 1;
        }
        self.push_bytes(b"0x");
        self.push_bytes(&tmp[start..]);
    }
}

#[cfg(windows)]
unsafe extern "system" fn unhandled_exception_filter(info: *const EXCEPTION_POINTERS) -> i32 {
    let handle = CRASH_LOG_HANDLE.load(Ordering::Acquire);
    if !handle.is_null() {
        if let Some(info) = unsafe { info.as_ref() } {
            if let Some(record) = unsafe { info.ExceptionRecord.as_ref() } {
                let mut ft = FILETIME::default();
                unsafe { GetSystemTimeAsFileTime(&mut ft) };
                let ticks_100ns = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
                const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
                let unix_ms = ticks_100ns.saturating_sub(EPOCH_DIFF_100NS) / 10_000;
                let tid = unsafe { GetCurrentThreadId() };
                let addr = record.ExceptionAddress as usize;
                let base = MODULE_BASE.load(Ordering::Acquire);
                let mut out = StackBuf::new();
                out.push_bytes(b"utc_ms=");
                out.push_dec(unix_ms);
                out.push_bytes(b" tid=");
                out.push_dec(u64::from(tid));
                out.push_bytes(b" code=");
                out.push_hex(u64::from(record.ExceptionCode as u32), 8);
                out.push_bytes(b" flags=");
                out.push_hex(u64::from(record.ExceptionFlags), 1);
                out.push_bytes(b" addr=");
                out.push_hex(addr as u64, 1);
                out.push_bytes(b" base=");
                out.push_hex(base as u64, 1);
                if base != 0 && addr >= base {
                    out.push_bytes(b" rva=");
                    out.push_hex((addr - base) as u64, 1);
                }
                out.push_bytes(b"\n");
                let mut written = 0u32;
                let _ = unsafe {
                    WriteFile(
                        handle,
                        out.buf.as_ptr(),
                        out.len as u32,
                        &mut written,
                        null_mut(),
                    )
                };
            }
        }
    }
    EXCEPTION_CONTINUE_SEARCH
}

#[cfg(windows)]
struct ProcThreadAttrList(Vec<usize>);

#[cfg(windows)]
impl ProcThreadAttrList {
    fn desktop_app_breakaway() -> Option<Self> {
        let mut size = 0usize;
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
        if size == 0 {
            return None;
        }
        let mut buf = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = buf.as_mut_ptr().cast();
        if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) } == 0 {
            return None;
        }
        // Win32 retains this pointer until DeleteProcThreadAttributeList.
        static POLICY: u32 = 0x01 | 0x04; // DESKTOP_APP_BREAKAWAY_ENABLE_PROCESS_TREE | OVERRIDE
        if unsafe {
            UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY as usize,
                std::ptr::from_ref(&POLICY).cast_mut().cast(),
                size_of::<u32>(),
                null_mut(),
                null_mut(),
            )
        } == 0
        {
            unsafe { DeleteProcThreadAttributeList(list) };
            return None;
        }
        Some(Self(buf))
    }

    fn as_mut_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }
}

#[cfg(windows)]
impl Drop for ProcThreadAttrList {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) };
    }
}

#[cfg(windows)]
fn extract_env_var(block: *const u16, key: &str) -> Option<OsString> {
    if block.is_null() {
        return None;
    }
    let mut offset = 0usize;
    loop {
        let mut len = 0usize;
        while unsafe { *block.add(offset + len) } != 0 {
            len += 1;
        }
        if len == 0 {
            break;
        }
        let slice = unsafe { std::slice::from_raw_parts(block.add(offset), len) };
        let entry = String::from_utf16_lossy(slice);
        if let Some((k, v)) = entry.split_once('=') {
            if k.eq_ignore_ascii_case(key) && !v.is_empty() {
                return Some(OsString::from(v));
            }
        }
        offset += len + 1;
    }
    None
}

#[cfg(windows)]
fn build_env_block_with_overrides(
    base_block: *const u16,
    overrides: &[(&str, &OsStr)],
) -> Vec<u16> {
    let mut entries: Vec<(String, String)> = Vec::new();
    if !base_block.is_null() {
        let mut offset = 0usize;
        loop {
            let mut len = 0usize;
            while unsafe { *base_block.add(offset + len) } != 0 {
                len += 1;
            }
            if len == 0 {
                break;
            }
            let slice = unsafe { std::slice::from_raw_parts(base_block.add(offset), len) };
            let entry = String::from_utf16_lossy(slice);
            if let Some((k, v)) = entry.split_once('=') {
                if !overrides.iter().any(|(ok, _)| ok.eq_ignore_ascii_case(k)) {
                    entries.push((k.to_string(), v.to_string()));
                }
            }
            offset += len + 1;
        }
    }
    for (k, v) in overrides {
        entries.push(((*k).to_string(), v.to_string_lossy().into_owned()));
    }
    entries.sort_by(|a, b| a.0.to_ascii_uppercase().cmp(&b.0.to_ascii_uppercase()));
    let mut out = Vec::new();
    for (k, v) in entries {
        out.extend(k.encode_utf16());
        out.push(b'=' as u16);
        out.extend(v.encode_utf16());
        out.push(0);
    }
    out.push(0);
    out
}

#[cfg(windows)]
fn prelogin_profile_record_path() -> std::path::PathBuf {
    let program_data = std::env::var_os("ProgramData")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\ProgramData"));
    program_data.join("PiuLink").join("prelogin-profile.txt")
}

#[cfg(windows)]
fn write_prelogin_profile_if_changed(record: &Path, content: &str) -> io::Result<bool> {
    let sddl = is_system_or_elevated_admin().then_some(ADMIN_SYSTEM_FILE_SDDL);
    if let Ok(mut f) =
        open_regular_file_no_reparse_with_sddl(record, FILE_GENERIC_READ, OPEN_EXISTING, sddl)
    {
        use std::io::Read;
        let mut existing = String::new();
        if f.read_to_string(&mut existing).is_ok() && existing == content {
            return Ok(false);
        }
    }
    if let Some(parent) = record.parent() {
        let base = parent.parent().unwrap_or(parent);
        ensure_programdata_piulink_dir(base, parent)?;
    }
    let mut file = open_regular_file_no_reparse_with_sddl(
        record,
        FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        CREATE_ALWAYS,
        sddl,
    )?;
    use std::io::Write;
    file.write_all(content.as_bytes())?;
    file.flush()?;
    Ok(true)
}

#[cfg(windows)]
fn save_prelogin_local_app_data(token: &OwnedHandle) {
    let mut env = null_mut();
    if unsafe { CreateEnvironmentBlock(&mut env, token.as_raw_handle(), 0) } == 0 || env.is_null() {
        return;
    }
    let _guard = Environment(env);
    let Some(local_app_data) = extract_env_var(env.cast(), "LOCALAPPDATA") else {
        return;
    };
    let path = std::path::PathBuf::from(&local_app_data);
    if !path.is_absolute() {
        return;
    }
    let record = prelogin_profile_record_path();
    if let Ok(sid) = owned_vdd_broker::user_sid(token) {
        let content = format!("{sid}\n{}", path.display());
        let _ = write_prelogin_profile_if_changed(&record, &content);
    }
}

#[cfg(windows)]
fn load_prelogin_local_app_data() -> Option<(std::path::PathBuf, Option<String>)> {
    let raw = std::fs::read_to_string(prelogin_profile_record_path()).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Older installations recorded the path alone. They can still start on the
    // lock screen, but must replace the worker at the next interactive sign-in.
    let (path, owner) = match trimmed.split_once('\n') {
        Some((sid, path)) => (path, Some(sid.trim().to_owned())),
        None => (trimmed, None),
    };
    let path = std::path::PathBuf::from(path);
    (path.is_absolute() && path.join("PiuLink").join("RustHost").is_dir()).then_some((path, owner))
}

#[cfg(windows)]
fn launch_in_session(
    token: &OwnedHandle,
    executable: &Path,
    arguments: &str,
    flags: u32,
) -> io::Result<(OwnedHandle, OwnedHandle)> {
    launch_in_session_ex(token, executable, arguments, flags, "winsta0\\default", &[])
}

#[cfg(windows)]
const STREAM_HOST_LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;

#[cfg(windows)]
struct ImpersonationGuard;

#[cfg(windows)]
impl ImpersonationGuard {
    fn impersonate(token: &OwnedHandle) -> io::Result<Self> {
        checked(unsafe { ImpersonateLoggedOnUser(token.as_raw_handle()) })?;
        Ok(Self)
    }
}

#[cfg(windows)]
impl Drop for ImpersonationGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = RevertToSelf();
        }
    }
}

#[cfg(windows)]
fn verify_handle_not_reparse_dir(handle: HANDLE) -> io::Result<()> {
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    checked(unsafe { GetFileInformationByHandle(handle, &mut info) })?;
    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "directory is a reparse point",
        ));
    }
    if (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "target path is not a directory",
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn open_dir_handle_no_reparse(path: &Path) -> io::Result<OwnedHandle> {
    let w = wide(path.as_os_str());
    let handle = unsafe {
        CreateFileW(
            w.as_ptr(),
            FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let owned = unsafe { OwnedHandle::from_raw_handle(handle) };
    verify_handle_not_reparse_dir(owned.as_raw_handle())?;
    Ok(owned)
}

#[cfg(windows)]
fn ensure_safe_dir_chain(base: &Path, leaf: &Path) -> io::Result<()> {
    let _ = open_dir_handle_no_reparse(base)?;
    let Ok(rel) = leaf.strip_prefix(base) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "leaf directory is not under base",
        ));
    };
    let mut cur = base.to_path_buf();
    for comp in rel.components() {
        cur.push(comp.as_os_str());
        let w = wide(cur.as_os_str());
        let created = unsafe { CreateDirectoryW(w.as_ptr(), null()) };
        if created == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
                return Err(err);
            }
        }
        let _ = open_dir_handle_no_reparse(&cur)?;
    }
    Ok(())
}

#[cfg(windows)]
fn apply_protected_sddl(handle: HANDLE, sddl_str: &str) -> io::Result<()> {
    let sddl = wide(OsStr::new(sddl_str));
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    checked(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1 as u32,
            &mut sd,
            null_mut(),
        )
    })?;
    struct SdGuard(PSECURITY_DESCRIPTOR);
    impl Drop for SdGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { LocalFree(self.0.cast()) };
            }
        }
    }
    let _sd_guard = SdGuard(sd);

    let mut dacl_present: i32 = 0;
    let mut dacl: *mut ACL = null_mut();
    let mut dacl_defaulted: i32 = 0;
    checked(unsafe {
        GetSecurityDescriptorDacl(sd, &mut dacl_present, &mut dacl, &mut dacl_defaulted)
    })?;
    let status = unsafe {
        SetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            dacl,
            null_mut(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    Ok(())
}

#[cfg(windows)]
fn harden_dir_sddl(path: &Path, sddl_str: &str) -> io::Result<()> {
    const READ_CONTROL: u32 = 0x0002_0000;
    const WRITE_DAC: u32 = 0x0004_0000;
    let w = wide(path.as_os_str());
    let handle = unsafe {
        CreateFileW(
            w.as_ptr(),
            FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let owned = unsafe { OwnedHandle::from_raw_handle(handle) };
    verify_handle_not_reparse_dir(owned.as_raw_handle())?;
    apply_protected_sddl(owned.as_raw_handle(), sddl_str)
}

#[cfg(windows)]
fn harden_dir_admin_system_only(path: &Path) -> io::Result<()> {
    // SYSTEM + Builtin Administrators full control, protected from untrusted ProgramData inheritance.
    harden_dir_sddl(path, "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)")
}

#[cfg(windows)]
fn harden_file_admin_system_only(path: &Path) -> io::Result<()> {
    const READ_CONTROL: u32 = 0x0002_0000;
    const WRITE_DAC: u32 = 0x0004_0000;
    let w = wide(path.as_os_str());
    let handle = unsafe {
        CreateFileW(
            w.as_ptr(),
            FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let owned = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    checked(unsafe { GetFileInformationByHandle(owned.as_raw_handle(), &mut info) })?;
    if (info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)) != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing reparse point or directory target",
        ));
    }
    apply_protected_sddl(owned.as_raw_handle(), "D:P(A;;FA;;;SY)(A;;FA;;;BA)")
}

#[cfg(windows)]
fn is_system_or_elevated_admin() -> bool {
    for well_known in [WinLocalSystemSid, WinBuiltinAdministratorsSid] {
        let mut sid = [0u8; 68];
        let mut len = sid.len() as u32;
        if unsafe { CreateWellKnownSid(well_known, null_mut(), sid.as_mut_ptr().cast(), &mut len) }
            != 0
        {
            let mut is_member = 0;
            if unsafe { CheckTokenMembership(null_mut(), sid.as_mut_ptr().cast(), &mut is_member) }
                != 0
                && is_member != 0
            {
                return true;
            }
        }
    }
    false
}

#[cfg(windows)]
fn ensure_programdata_piulink_dir(program_data: &Path, piulink_dir: &Path) -> io::Result<()> {
    ensure_safe_dir_chain(program_data, piulink_dir)?;
    if is_system_or_elevated_admin() {
        // Keep shared %ProgramData%\PiuLink readable/traversable for non-admin user processes
        // (e.g. owned-vdd-lease.marker, host-settings.json), while denying write/delete.
        // Service-private files and subdirectories (logs\, prelogin-profile.txt, service-crash.log)
        // are hardened individually as SYSTEM + Administrators only.
        harden_dir_sddl(piulink_dir, "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;GRGX;;;BU)")?;
    }
    Ok(())
}

#[cfg(windows)]
const ADMIN_SYSTEM_FILE_SDDL: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)";

#[cfg(windows)]
fn open_regular_file_no_reparse(
    path: &Path,
    desired_access: u32,
    creation_disposition: u32,
) -> io::Result<std::fs::File> {
    open_regular_file_no_reparse_with_sddl(path, desired_access, creation_disposition, None)
}

#[cfg(windows)]
fn open_regular_file_no_reparse_with_sddl(
    path: &Path,
    desired_access: u32,
    creation_disposition: u32,
    sddl_str: Option<&str>,
) -> io::Result<std::fs::File> {
    let w = wide(path.as_os_str());
    struct SdGuard(PSECURITY_DESCRIPTOR);
    impl Drop for SdGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { LocalFree(self.0.cast()) };
            }
        }
    }
    let mut sd_guard = SdGuard(null_mut());
    let mut sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 0,
    };
    let sa_ptr = if let Some(sddl) = sddl_str {
        let sddl_w = wide(OsStr::new(sddl));
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        checked(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl_w.as_ptr(),
                SDDL_REVISION_1 as u32,
                &mut sd,
                null_mut(),
            )
        })?;
        sd_guard.0 = sd;
        sa.lpSecurityDescriptor = sd;
        &sa as *const SECURITY_ATTRIBUTES
    } else {
        null()
    };
    const READ_CONTROL: u32 = 0x0002_0000;
    const WRITE_DAC: u32 = 0x0004_0000;
    let acl_access = if sddl_str.is_some() {
        READ_CONTROL | WRITE_DAC
    } else {
        0
    };
    let handle = unsafe {
        CreateFileW(
            w.as_ptr(),
            desired_access | acl_access | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            sa_ptr,
            creation_disposition,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let owned = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    checked(unsafe { GetFileInformationByHandle(owned.as_raw_handle(), &mut info) })?;
    if (info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)) != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing reparse point or directory file target",
        ));
    }
    if info.nNumberOfLinks > 1 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing hard-linked file target",
        ));
    }
    // `CreateFileW` ignores `lpSecurityDescriptor` when opening an already-existing file;
    // explicitly enforce the protected DACL directly on the verified open file handle.
    if let Some(sddl) = sddl_str {
        apply_protected_sddl(owned.as_raw_handle(), sddl)?;
    }
    Ok(std::fs::File::from(owned))
}

#[cfg(windows)]
fn delete_verified_file_handle(file: std::fs::File) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    checked(unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&info as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    })?;
    drop(file);
    Ok(())
}

#[cfg(windows)]
fn prepare_and_open_log_file(base: &Path, dir: &Path, file_name: &str, backup_name: &str) -> Option<std::fs::File> {
    if let Err(err) = ensure_safe_dir_chain(base, dir) {
        eprintln!("Service: refusing unsafe log directory {}: {err}", dir.display());
        return None;
    }
    let path = dir.join(file_name);
    let backup = dir.join(backup_name);
    let retention = Duration::from_secs(7 * 24 * 60 * 60);

    if let Ok(backup_file) =
        open_regular_file_no_reparse(&backup, DELETE, OPEN_EXISTING)
    {
        if backup_file
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|m| m.elapsed().ok())
            .is_some_and(|age| age > retention)
        {
            let _ = delete_verified_file_handle(backup_file);
        }
    }

    if let Ok(existing) = open_regular_file_no_reparse(&path, DELETE, OPEN_EXISTING) {
        if let Ok(meta) = existing.metadata() {
            let expired = meta
                .modified()
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|age| age > retention);
            if expired {
                let _ = delete_verified_file_handle(existing);
            } else if meta.len() >= STREAM_HOST_LOG_MAX_BYTES {
                drop(existing);
                if let Ok(old_backup) =
                    open_regular_file_no_reparse(&backup, DELETE, OPEN_EXISTING)
                {
                    let _ = delete_verified_file_handle(old_backup);
                }
                if open_regular_file_no_reparse(&path, FILE_READ_ATTRIBUTES, OPEN_EXISTING).is_ok() {
                    let src_w = wide(path.as_os_str());
                    let dst_w = wide(backup.as_os_str());
                    if unsafe { MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), MOVEFILE_REPLACE_EXISTING) } == 0 {
                        eprintln!(
                            "Service: failed to rotate {}: {}",
                            file_name,
                            io::Error::last_os_error()
                        );
                    }
                }
            }
        }
    }

    let file = match open_regular_file_no_reparse(&path, FILE_APPEND_DATA, OPEN_ALWAYS) {
        Ok(file) => file,
        Err(err) => {
            eprintln!("Service: failed to open {}: {err}", path.display());
            return None;
        }
    };
    if unsafe { SetHandleInformation(file.as_raw_handle(), HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
        eprintln!(
            "Service: failed to mark {} handle inheritable: {}",
            file_name,
            io::Error::last_os_error()
        );
        return None;
    }
    Some(file)
}

#[cfg(windows)]
fn open_stream_host_log(local_app_data: &OsStr, token: &OwnedHandle) -> Option<std::fs::File> {
    // Impersonate the target user token before touching user-writable %LOCALAPPDATA%
    // so SYSTEM never performs privileged file operations on user-controlled paths.
    let _impersonation = match ImpersonationGuard::impersonate(token) {
        Ok(guard) => guard,
        Err(err) => {
            eprintln!("Service: failed to impersonate user token for log open: {err}");
            return None;
        }
    };
    let base = std::path::PathBuf::from(local_app_data);
    let dir = base
        .join("ATIPiu Labs")
        .join("PiuLink Host")
        .join("logs");
    prepare_and_open_log_file(&base, &dir, "stream-host.log", "stream-host.log.1")
}

#[cfg(windows)]
fn open_prelogin_stream_host_log() -> Option<std::fs::File> {
    let base = std::env::var_os("ProgramData")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\ProgramData"));
    let piulink_dir = base.join("PiuLink");
    if let Err(err) = ensure_programdata_piulink_dir(&base, &piulink_dir) {
        eprintln!("Service: failed to harden {}: {err}", piulink_dir.display());
        return None;
    }
    let dir = piulink_dir.join("logs");
    if let Err(err) = ensure_safe_dir_chain(&base, &dir) {
        eprintln!("Service: refusing unsafe prelogin log directory {}: {err}", dir.display());
        return None;
    }
    if is_system_or_elevated_admin() {
        if let Err(err) = harden_dir_admin_system_only(&dir) {
            eprintln!("Service: failed to harden {}: {err}", dir.display());
            return None;
        }
    }
    prepare_and_open_log_file(&base, &dir, "prelogin-host.log", "prelogin-host.log.1")
}

#[cfg(windows)]
fn launch_in_session_ex(
    token: &OwnedHandle,
    executable: &Path,
    arguments: &str,
    flags: u32,
    desktop_name: &str,
    extra_env: &[(&str, &OsStr)],
) -> io::Result<(OwnedHandle, OwnedHandle)> {
    let app = wide(executable.as_os_str());
    let parent_dir = executable.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("executable has no parent directory: {}", executable.display()),
        )
    })?;
    let cwd = wide(parent_dir.as_os_str());
    let mut command = OsString::from("\"");
    command.push(executable.as_os_str());
    command.push("\" ");
    command.push(arguments);
    let mut args = wide(&command);
    let mut desktop = wide(OsStr::new(desktop_name));
    let redirect_stream_host = executable
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("piulink-stream-host.exe"));
    unsafe {
        let mut env = null_mut();
        checked(CreateEnvironmentBlock(&mut env, token.as_raw_handle(), 0))?;
        let environment = Environment(env);
        let mut custom_env = if extra_env.is_empty() {
            None
        } else {
            Some(build_env_block_with_overrides(environment.0.cast(), extra_env))
        };
        let env_ptr = custom_env
            .as_mut()
            .map(|buf| buf.as_mut_ptr().cast())
            .unwrap_or(environment.0);
        let is_prelogin_override = extra_env
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("PIULINK_PROFILE_LOCALAPPDATA"));
        // Never open/rotate logs inside user-writable %LOCALAPPDATA% when running as pre-login SYSTEM;
        // redirect pre-login worker output to SYSTEM-owned %ProgramData%\PiuLink\logs\prelogin-host.log.
        let log_file = if redirect_stream_host && is_prelogin_override {
            open_prelogin_stream_host_log()
        } else if redirect_stream_host {
            extra_env
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("LOCALAPPDATA"))
                .map(|(_, v)| v.to_os_string())
                .or_else(|| extract_env_var(environment.0.cast(), "LOCALAPPDATA"))
                .and_then(|dir| open_stream_host_log(&dir, token))
        } else {
            None
        };
        let inherit_handles = i32::from(log_file.is_some());
        let apply_std_handles = |startup: &mut STARTUPINFOW| {
            if let Some(ref file) = log_file {
                startup.dwFlags |= STARTF_USESTDHANDLES;
                startup.hStdInput = INVALID_HANDLE_VALUE;
                startup.hStdOutput = file.as_raw_handle();
                startup.hStdError = file.as_raw_handle();
            }
        };
        let mut info = PROCESS_INFORMATION::default();
        if let Some(mut attrs) = ProcThreadAttrList::desktop_app_breakaway() {
            let mut startup_ex = STARTUPINFOEXW {
                StartupInfo: STARTUPINFOW {
                    cb: size_of::<STARTUPINFOEXW>() as u32,
                    lpDesktop: desktop.as_mut_ptr(),
                    ..Default::default()
                },
                lpAttributeList: attrs.as_mut_ptr(),
            };
            apply_std_handles(&mut startup_ex.StartupInfo);
            let result = CreateProcessAsUserW(
                token.as_raw_handle(),
                app.as_ptr(),
                args.as_mut_ptr(),
                null(),
                null(),
                inherit_handles,
                flags | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                env_ptr,
                cwd.as_ptr(),
                (&startup_ex as *const STARTUPINFOEXW).cast(),
                &mut info,
            );
            if result != 0 {
                return Ok((
                    OwnedHandle::from_raw_handle(info.hProcess),
                    OwnedHandle::from_raw_handle(info.hThread),
                ));
            }
        }

        let mut startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: desktop.as_mut_ptr(),
            ..Default::default()
        };
        apply_std_handles(&mut startup);
        checked(CreateProcessAsUserW(
            token.as_raw_handle(),
            app.as_ptr(),
            args.as_mut_ptr(),
            null(),
            null(),
            inherit_handles,
            flags | CREATE_UNICODE_ENVIRONMENT,
            env_ptr,
            cwd.as_ptr(),
            &startup,
            &mut info,
        ))?;
        Ok((
            OwnedHandle::from_raw_handle(info.hProcess),
            OwnedHandle::from_raw_handle(info.hThread),
        ))
    }
}

#[cfg(windows)]
fn token_with_ui_access(token: &OwnedHandle) -> io::Result<OwnedHandle> {
    const DUPLICATE_RIGHTS: u32 = TOKEN_QUERY
        | TOKEN_DUPLICATE
        | TOKEN_ASSIGN_PRIMARY
        | TOKEN_ADJUST_DEFAULT
        | TOKEN_ADJUST_SESSIONID;
    let mut duplicated = null_mut();
    checked(unsafe {
        DuplicateTokenEx(
            token.as_raw_handle(),
            DUPLICATE_RIGHTS,
            null(),
            SecurityImpersonation,
            TokenPrimary,
            &mut duplicated,
        )
    })?;
    let duplicated = unsafe { OwnedHandle::from_raw_handle(duplicated) };
    let ui_access: u32 = 1;
    checked(unsafe {
        SetTokenInformation(
            duplicated.as_raw_handle(),
            TokenUIAccess,
            (&ui_access as *const u32).cast(),
            size_of::<u32>() as u32,
        )
    })?;
    Ok(duplicated)
}

#[cfg(windows)]
fn system_session_token(session: u32) -> io::Result<OwnedHandle> {
    const DUPLICATE_RIGHTS: u32 = TOKEN_QUERY
        | TOKEN_DUPLICATE
        | TOKEN_ASSIGN_PRIMARY
        | TOKEN_ADJUST_DEFAULT
        | TOKEN_ADJUST_SESSIONID;
    let mut current = null_mut();
    checked(unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE | TOKEN_QUERY, &mut current)
    })?;
    let current = unsafe { OwnedHandle::from_raw_handle(current) };
    let mut duplicated = null_mut();
    checked(unsafe {
        DuplicateTokenEx(
            current.as_raw_handle(),
            DUPLICATE_RIGHTS,
            null(),
            SecurityImpersonation,
            TokenPrimary,
            &mut duplicated,
        )
    })?;
    let duplicated = unsafe { OwnedHandle::from_raw_handle(duplicated) };
    checked(unsafe {
        SetTokenInformation(
            duplicated.as_raw_handle(),
            TokenSessionId,
            (&session as *const u32).cast(),
            size_of::<u32>() as u32,
        )
    })?;
    let ui_access: u32 = 1;
    if let Err(err) = checked(unsafe {
        SetTokenInformation(
            duplicated.as_raw_handle(),
            TokenUIAccess,
            (&ui_access as *const u32).cast(),
            size_of::<u32>() as u32,
        )
    }) {
        eprintln!("Service: failed to set TokenUIAccess on system session token: {err}");
    }
    Ok(duplicated)
}

#[cfg(windows)]
const GRACEFUL_STOP_MS: u32 = 20_000;

#[cfg(windows)]
fn await_graceful_exit(signal: impl FnOnce() -> bool, wait: impl FnOnce(u32) -> bool) -> bool {
    signal() && wait(GRACEFUL_STOP_MS)
}

#[cfg(windows)]
enum SignIn {
    Unchanged,
    Adopted,
    Restart,
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreloginSignInDecision {
    RestartIntoUserSession,
    AdoptWhileStreaming,
    KeepAdopted,
}

#[cfg(windows)]
const PRELOGIN_STREAM_PROBE_INITIAL: Duration = Duration::from_millis(250);
#[cfg(windows)]
const PRELOGIN_STREAM_PROBE_MAX: Duration = Duration::from_secs(5);
#[cfg(windows)]
const SESSION_CHANGE_GRACE: Duration = Duration::from_secs(3);

#[cfg(windows)]
#[derive(Debug)]
struct PreloginStreamProbeBackoff {
    next_probe_at: Option<std::time::Instant>,
    interval: Duration,
}

#[cfg(windows)]
impl Default for PreloginStreamProbeBackoff {
    fn default() -> Self {
        Self {
            next_probe_at: None,
            interval: PRELOGIN_STREAM_PROBE_INITIAL,
        }
    }
}

#[cfg(windows)]
impl PreloginStreamProbeBackoff {
    fn due(&self, now: std::time::Instant) -> bool {
        self.next_probe_at.is_none_or(|at| now >= at)
    }

    fn record_probe(&mut self, now: std::time::Instant) -> Duration {
        let used = self.interval;
        self.next_probe_at = Some(now + used);
        self.interval = (used * 2).min(PRELOGIN_STREAM_PROBE_MAX);
        used
    }

    fn reset(&mut self) {
        self.next_probe_at = None;
        self.interval = PRELOGIN_STREAM_PROBE_INITIAL;
    }
}

#[cfg(windows)]
#[derive(Default)]
struct SessionChangeDebouncer {
    mismatch_since: Option<std::time::Instant>,
}

#[cfg(windows)]
impl SessionChangeDebouncer {
    /// Returns `true` only when `active_session` has differed from `worker_session`
    /// continuously for at least `SESSION_CHANGE_GRACE`. This prevents transient
    /// `0xFFFFFFFF` / lock-screen console transitions from killing an active stream.
    fn should_teardown(
        &mut self,
        worker_session: u32,
        active_session: Option<u32>,
        now: std::time::Instant,
    ) -> bool {
        if active_session == Some(worker_session) {
            self.mismatch_since = None;
            return false;
        }
        let since = *self.mismatch_since.get_or_insert(now);
        if now.saturating_duration_since(since) >= SESSION_CHANGE_GRACE {
            self.mismatch_since = None;
            true
        } else {
            false
        }
    }

    fn reset(&mut self) {
        self.mismatch_since = None;
    }
}

#[cfg(windows)]
fn decide_prelogin_sign_in(
    user_signed_in: bool,
    owner_matches: bool,
    active_stream: bool,
) -> PreloginSignInDecision {
    if !owner_matches || !active_stream {
        PreloginSignInDecision::RestartIntoUserSession
    } else if !user_signed_in {
        PreloginSignInDecision::AdoptWhileStreaming
    } else {
        PreloginSignInDecision::KeepAdopted
    }
}

#[cfg(windows)]
fn parse_serverinfo_active_stream(response: &str) -> bool {
    if response.contains("SUNSHINE_SERVER_BUSY") {
        return true;
    }
    if let Some(start) = response.find("<currentgame>") {
        let rest = &response[start + "<currentgame>".len()..];
        if let Some(end) = rest.find("</currentgame>") {
            let value = rest[..end].trim();
            return !value.is_empty() && value != "0";
        }
    }
    false
}

#[cfg(windows)]
#[path = "../configured_port.rs"]
mod configured_port;

#[cfg(windows)]
fn prelogin_worker_has_active_stream() -> bool {
    let configured = load_prelogin_local_app_data().and_then(|(base, _)| {
        std::fs::read_to_string(base.join("PiuLink").join("RustHost").join("host.conf")).ok()
    }).and_then(|raw| configured_port::parse_configured_port(&raw));
    let port = configured.unwrap_or(48989);
    probe_prelogin_stream(port) || (port == 47989 && probe_prelogin_stream(48989))
}

#[cfg(windows)]
fn probe_prelogin_stream(port: u16) -> bool {
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, SocketAddr, TcpStream};

    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(150)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    if stream
        .write_all(b"GET /serverinfo HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut buf = [0u8; 4096];
    let mut response = String::new();
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                response.push_str(&String::from_utf8_lossy(&buf[..n]));
                if response.len() >= 16_384 || response.contains("</root>") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    parse_serverinfo_active_stream(&response)
}

#[cfg(windows)]
const HEALTHY_UPTIME_RESET: Duration = Duration::from_secs(15);
#[cfg(windows)]
const WORKER_RECOVERY_SUPPRESS_THRESHOLD: u32 = 3;
#[cfg(windows)]
const MAX_PRELOGIN_TRAY_RETRIES: u32 = 4;
#[cfg(windows)]
const MAX_PRELOGIN_BRIDGE_FAILURES: u32 = 5;

#[cfg(windows)]
fn should_run_worker_recovery(consecutive_failures: u32) -> bool {
    consecutive_failures < WORKER_RECOVERY_SUPPRESS_THRESHOLD
}

#[cfg(windows)]
const EXIT_ALREADY_RUNNING: u32 = 2;

#[cfg(windows)]
fn worker_restart_backoff(failures: u32) -> Duration {
    match failures {
        0 | 1 => Duration::from_secs(5),
        2 => Duration::from_secs(10),
        3 => Duration::from_secs(20),
        4 => Duration::from_secs(40),
        _ => Duration::from_secs(60),
    }
}

#[cfg(windows)]
fn worker_exit_backoff(failures: u32, exit_code: Option<u32>) -> Duration {
    if exit_code == Some(EXIT_ALREADY_RUNNING) {
        match failures {
            0 | 1 => Duration::from_secs(30),
            2 => Duration::from_secs(60),
            _ => Duration::from_secs(120),
        }
    } else {
        worker_restart_backoff(failures)
    }
}

#[cfg(windows)]
const TRAY_HEALTH_CHECK_INTERVAL: Duration = Duration::from_secs(10);

#[cfg(windows)]
fn is_host_tray_running_in_session(session: u32) -> Option<bool> {
    let mut infos: *mut WTS_PROCESS_INFOW = null_mut();
    let mut count: u32 = 0;
    let ok = unsafe { WTSEnumerateProcessesW(null_mut(), 0, 1, &mut infos, &mut count) };
    if ok == 0 || infos.is_null() {
        return None;
    }
    let slice = unsafe { std::slice::from_raw_parts(infos, count as usize) };
    let mut found = false;
    for info in slice {
        if info.SessionId != session || info.pProcessName.is_null() {
            continue;
        }
        let mut len = 0usize;
        unsafe {
            while *info.pProcessName.add(len) != 0 && len < 260 {
                len += 1;
            }
            let name = String::from_utf16_lossy(std::slice::from_raw_parts(info.pProcessName, len));
            if name.eq_ignore_ascii_case("PiuLink.Host.exe") {
                found = true;
                break;
            }
        }
    }
    unsafe { WTSFreeMemory(infos.cast()) };
    Some(found)
}

#[cfg(windows)]
fn format_worker_exit_log(
    session: u32,
    exit_code: Option<u32>,
    failures: u32,
    delay: Duration,
) -> String {
    if exit_code == Some(EXIT_ALREADY_RUNNING) {
        format!(
            "Service: worker(session={session}) exited — 检测到旧实例占用单实例锁（exit code 2），请检查残留 PiuLink.Host / piulink-stream-host 进程或执行 --exit (failure={failures}, retrying in {} s)",
            delay.as_secs()
        )
    } else {
        let code_text = exit_code.map_or_else(|| "unknown".to_string(), |c| c.to_string());
        format!(
            "Service: worker(session={session}) exited (code={code_text}, failure={failures}, retrying in {} s)",
            delay.as_secs()
        )
    }
}

#[cfg(windows)]
const REPEATED_LOG_SUMMARY_INTERVAL: u32 = 10;

#[cfg(windows)]
#[derive(Default)]
struct RepeatedLogSuppressor {
    last_key: Option<String>,
    last_message: Option<String>,
    suppressed: u32,
}

#[cfg(windows)]
impl RepeatedLogSuppressor {
    /// Returns `Some(line)` when the message should be emitted, or `None` if suppressed.
    /// Deduplicates by `key` so messages with incrementing attempt counters are still collapsed.
    fn filter(&mut self, key: &str, message: String) -> Option<String> {
        if self.last_key.as_deref() == Some(key) {
            self.suppressed = self.suppressed.saturating_add(1);
            self.last_message = Some(message.clone());
            if self.suppressed.is_multiple_of(REPEATED_LOG_SUMMARY_INTERVAL) {
                return Some(format!(
                    "{message} (repeated {} additional times)",
                    self.suppressed
                ));
            }
            return None;
        }
        let prefix = if self.suppressed > 0 {
            let prev = self.last_message.as_deref().unwrap_or("");
            let count = self.suppressed;
            self.suppressed = 0;
            Some(format!("(previous log suppressed {count}x: {prev}) "))
        } else {
            None
        };
        self.last_key = Some(key.to_owned());
        self.last_message = Some(message.clone());
        Some(match prefix {
            Some(p) => format!("{p}{message}"),
            None => message,
        })
    }

    fn reset(&mut self) -> Option<String> {
        let suppressed = std::mem::take(&mut self.suppressed);
        self.last_key = None;
        let prev = self.last_message.take();
        if suppressed > 0 {
            Some(format!(
                "Service: previous error stopped after {suppressed} suppressed repeat(s): {}",
                prev.as_deref().unwrap_or("")
            ))
        } else {
            None
        }
    }
}

#[cfg(windows)]
fn prelogin_tray_backoff(failures: u32) -> Option<Duration> {
    match failures {
        0 | 1 => Some(Duration::from_secs(5)),
        2 => Some(Duration::from_secs(15)),
        3 => Some(Duration::from_secs(30)),
        _ => None,
    }
}

#[cfg(windows)]
fn prelogin_bridge_backoff(failures: u32) -> Option<Duration> {
    match failures {
        0 | 1 => Some(Duration::from_secs(3)),
        2 => Some(Duration::from_secs(6)),
        3 => Some(Duration::from_secs(15)),
        4 => Some(Duration::from_secs(30)),
        _ => None,
    }
}

#[cfg(windows)]
#[derive(Default)]
struct PreloginTrayRetry {
    failures: u32,
    retry_at: Option<std::time::Instant>,
}

#[cfg(windows)]
impl PreloginTrayRetry {
    fn ready(&self, now: std::time::Instant) -> bool {
        self.retry_at.is_none_or(|at| now >= at)
    }

    fn record_failure(&mut self, now: std::time::Instant) -> Option<Duration> {
        self.failures = self.failures.saturating_add(1);
        let delay = prelogin_tray_backoff(self.failures);
        self.retry_at = delay.map(|d| now + d);
        delay
    }

    fn reset(&mut self) {
        self.failures = 0;
        self.retry_at = None;
    }
}

#[cfg(windows)]
#[derive(Default)]
struct BridgeRestartState {
    started_at: Option<std::time::Instant>,
    last_alive_at: Option<std::time::Instant>,
    retry_at: Option<std::time::Instant>,
    failures: u32,
}

#[cfg(windows)]
impl BridgeRestartState {
    fn mark_started(&mut self, now: std::time::Instant) {
        self.started_at = Some(now);
        self.last_alive_at = Some(now);
        self.retry_at = None;
    }

    fn mark_alive(&mut self, now: std::time::Instant) {
        if self.started_at.is_none() {
            self.started_at = Some(now);
        }
        self.last_alive_at = Some(now);
        self.maybe_reset_healthy();
    }

    fn confirmed_uptime(&self) -> Option<Duration> {
        let started = self.started_at?;
        let alive = self.last_alive_at?;
        Some(alive.saturating_duration_since(started))
    }

    fn maybe_reset_healthy(&mut self) {
        if self
            .confirmed_uptime()
            .is_some_and(|uptime| uptime >= HEALTHY_UPTIME_RESET)
        {
            self.failures = 0;
        }
    }

    fn record_failure_with_code(
        &mut self,
        now: std::time::Instant,
        exit_code: Option<u32>,
    ) -> Option<Duration> {
        self.maybe_reset_healthy();
        self.failures = self.failures.saturating_add(1);
        self.started_at = None;
        self.last_alive_at = None;
        let delay = if exit_code == Some(EXIT_ALREADY_RUNNING) {
            match self.failures {
                1 => Some(Duration::from_secs(30)),
                2 => Some(Duration::from_secs(60)),
                _ => None,
            }
        } else {
            prelogin_bridge_backoff(self.failures)
        };
        self.retry_at = delay.map(|d| now + d);
        delay
    }

    fn record_failure(&mut self, now: std::time::Instant) -> Option<Duration> {
        self.record_failure_with_code(now, None)
    }

    fn should_restart(&self, now: std::time::Instant) -> bool {
        self.retry_at.is_some_and(|at| now >= at)
    }

    fn clear(&mut self) {
        self.started_at = None;
        self.last_alive_at = None;
        self.retry_at = None;
        self.failures = 0;
    }
}

#[cfg(windows)]
fn reset_tray_watchdog_for_worker_restart(
    tray_session: &mut Option<u32>,
    tray_watchdog: &mut BridgeRestartState,
    tray_check_at: &mut Option<std::time::Instant>,
    tray_circuit_logged: &mut bool,
) {
    *tray_session = None;
    tray_watchdog.clear();
    *tray_check_at = None;
    *tray_circuit_logged = false;
}

#[cfg(windows)]
struct Worker {
    session: u32,
    token: OwnedHandle,
    prelogin: bool,
    user_signed_in: bool,
    suppress_recovery: bool,
    prelogin_owner: Option<String>,
    prelogin_local_app_data: Option<std::path::PathBuf>,
    stop_event: OwnedHandle,
    child: Option<Child>,
    display_broker: Option<OwnedDisplayBroker>,
    secure_input_helper: Option<Child>,
    secure_input_id: uuid::Uuid,
    pending_broker_reanchor: bool,
    prelogin_bridge: Option<Child>,
    prelogin_handoff_event: Option<OwnedHandle>,
    prelogin_token: Option<String>,
    prelogin_handoff_event_name: Option<String>,
    prelogin_bridge_state: BridgeRestartState,
    prelogin_tray_retry: PreloginTrayRetry,
    prelogin_stream_probe: PreloginStreamProbeBackoff,
}

#[cfg(windows)]
struct Child {
    process: OwnedHandle,
    job: OwnedHandle,
}

#[cfg(windows)]
impl Child {
    fn start(token: &OwnedHandle, arguments: &str) -> io::Result<Self> {
        let executable = std::env::current_exe()?.with_file_name("piulink-stream-host.exe");
        Self::start_executable(token, &executable, arguments)
    }

    fn start_executable(
        token: &OwnedHandle,
        executable: &Path,
        arguments: &str,
    ) -> io::Result<Self> {
        Self::start_executable_on_desktop(token, executable, arguments, "winsta0\\default")
    }

    fn start_executable_on_desktop(
        token: &OwnedHandle,
        executable: &Path,
        arguments: &str,
        desktop_name: &str,
    ) -> io::Result<Self> {
        Self::start_ex(token, executable, arguments, desktop_name, &[])
    }

    fn start_ex(
        token: &OwnedHandle,
        executable: &Path,
        arguments: &str,
        desktop_name: &str,
        extra_env: &[(&str, &OsStr)],
    ) -> io::Result<Self> {
        unsafe {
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
            let (process, thread) = launch_in_session_ex(
                token,
                executable,
                arguments,
                CREATE_SUSPENDED | CREATE_NO_WINDOW,
                desktop_name,
                extra_env,
            )?;
            if let Err(e) = checked(AssignProcessToJobObject(raw_job, process.as_raw_handle())) {
                TerminateProcess(process.as_raw_handle(), 1);
                return Err(e);
            }
            if ResumeThread(thread.as_raw_handle()) == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { process, job })
        }
    }
}
#[cfg(windows)]
impl Drop for Child {
    fn drop(&mut self) {
        unsafe {
            TerminateJobObject(self.job.as_raw_handle(), 0);
            WaitForSingleObject(self.process.as_raw_handle(), 5000);
        }
    }
}
#[cfg(windows)]
impl Worker {
    fn create_named_event(event_name: &str) -> io::Result<OwnedHandle> {
        let name = wide(OsStr::new(event_name));
        // Session 0 owns and signals the event. The worker/bridge can wait and verify its owner.
        let dacl = wide(OsStr::new("O:SYD:P(A;;GA;;;SY)(A;;0x00120000;;;IU)"));
        let mut descriptor = null_mut();
        checked(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                dacl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        })?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        unsafe { SetLastError(0) };
        let event = unsafe { CreateEventW(&attributes, 1, 0, name.as_ptr()) };
        let status = unsafe { GetLastError() };
        unsafe { LocalFree(descriptor) };
        if event.is_null() {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(event) };
        if status == ERROR_ALREADY_EXISTS {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        Ok(handle)
    }

    fn create_stop_event(id: &uuid::Uuid) -> io::Result<OwnedHandle> {
        Self::create_named_event(&format!("Global\\PiuLinkRustStop-{id}"))
    }

    fn start(session: u32) -> io::Result<Self> {
        let mut raw = null_mut();
        let user_token_res = checked(unsafe { WTSQueryUserToken(session, &mut raw) });
        if let Err(err) = user_token_res {
            if err.raw_os_error() == Some(ERROR_NO_TOKEN as i32) {
                return Self::start_prelogin(session);
            }
            return Err(err);
        }
        let token = unsafe { OwnedHandle::from_raw_handle(raw) };
        save_prelogin_local_app_data(&token);
        let id = uuid::Uuid::new_v4();
        let stop_event = Self::create_stop_event(&id)?;
        // Create the first pipe instance before revealing the worker generation ID.
        let display_pipe = OwnedDisplayPipe::bind(&id.to_string(), &token, None);
        let ui_token = match token_with_ui_access(&token) {
            Ok(elevated_ui) => Some(elevated_ui),
            Err(error) => {
                eprintln!(
                    "PiuLink service: could not enable TokenUIAccess for interactive host worker ({error}); elevated prompts may block remote input"
                );
                None
            }
        };
        let child = match ui_token.as_ref() {
            Some(elevated_ui) => Child::start(elevated_ui, &format!("--installed --service-stop {id}"))
                .or_else(|_| Child::start(&token, &format!("--installed --service-stop {id}")))?,
            None => Child::start(&token, &format!("--installed --service-stop {id}"))?,
        };
        // A broker bind error disables device operations for this generation.
        let display_broker = match display_pipe.and_then(|pipe| pipe.serve(&child.process)) {
            Ok(broker) => Some(broker),
            Err(error) => {
                eprintln!("PiuLink service: owned display pipe unavailable for session {session}: {error}");
                None
            }
        };
        let secure_input_helper = Self::start_secure_input_helper(session, &id, &token, &child.process, None);
        Ok(Self {
            session,
            token,
            prelogin: false,
            user_signed_in: true,
            suppress_recovery: false,
            prelogin_owner: None,
            prelogin_local_app_data: None,
            stop_event,
            child: Some(child),
            display_broker,
            secure_input_helper,
            secure_input_id: id,
            pending_broker_reanchor: false,
            prelogin_bridge: None,
            prelogin_handoff_event: None,
            prelogin_token: None,
            prelogin_handoff_event_name: None,
            prelogin_bridge_state: BridgeRestartState::default(),
            prelogin_tray_retry: PreloginTrayRetry::default(),
            prelogin_stream_probe: PreloginStreamProbeBackoff::default(),
        })
    }

    fn start_prelogin(session: u32) -> io::Result<Self> {
        let (local_app_data, prelogin_owner) = load_prelogin_local_app_data()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no saved user profile for pre-login streaming"))?;
        let token = system_session_token(session)?;
        let id = uuid::Uuid::new_v4();
        let stop_event = Self::create_stop_event(&id)?;
        let handoff_event_name = format!("Global\\PiuLinkPreloginHandoff-{id}");
        let prelogin_handoff_event = Self::create_named_event(&handoff_event_name).ok();
        let display_pipe = OwnedDisplayPipe::bind(&id.to_string(), &token, Some("S-1-5-18"));
        let host_exe = std::env::current_exe()?.with_file_name("piulink-stream-host.exe");
        let prelogin_token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let extra_env = [
            ("LOCALAPPDATA", local_app_data.as_os_str()),
            ("PIULINK_PROFILE_LOCALAPPDATA", local_app_data.as_os_str()),
            ("PIULINK_PRELOGIN_ADMIN_TOKEN", OsStr::new(&prelogin_token)),
        ];
        let args = format!("--installed --service-stop {id}");
        let child = Child::start_ex(&token, &host_exe, &args, "winsta0\\Winlogon", &extra_env)
            .or_else(|_| Child::start_ex(&token, &host_exe, &args, "winsta0\\default", &extra_env))?;
        let display_broker = match display_pipe.and_then(|pipe| pipe.serve(&child.process)) {
            Ok(broker) => Some(broker),
            Err(error) => {
                eprintln!("PiuLink service: pre-login owned display pipe unavailable for session {session}: {error}");
                None
            }
        };
        let secure_input_helper =
            Self::start_secure_input_helper(session, &id, &token, &child.process, Some("S-1-5-18"));
        let handoff_name_opt = prelogin_handoff_event.as_ref().map(|_| handoff_event_name.clone());
        let prelogin_bridge = Self::start_prelogin_bridge(
            &token,
            &local_app_data,
            &prelogin_token,
            handoff_name_opt.as_deref(),
        );
        let mut prelogin_bridge_state = BridgeRestartState::default();
        let now = std::time::Instant::now();
        if prelogin_bridge.is_some() {
            prelogin_bridge_state.mark_started(now);
        } else {
            prelogin_bridge_state.record_failure(now);
        }
        Ok(Self {
            session,
            token,
            prelogin: true,
            user_signed_in: false,
            suppress_recovery: false,
            prelogin_owner,
            prelogin_local_app_data: Some(local_app_data),
            stop_event,
            child: Some(child),
            display_broker,
            secure_input_helper,
            secure_input_id: id,
            pending_broker_reanchor: true,
            prelogin_bridge,
            prelogin_handoff_event,
            prelogin_token: Some(prelogin_token),
            prelogin_handoff_event_name: handoff_name_opt,
            prelogin_bridge_state,
            prelogin_tray_retry: PreloginTrayRetry::default(),
            prelogin_stream_probe: PreloginStreamProbeBackoff::default(),
        })
    }

    fn start_prelogin_bridge(
        token: &OwnedHandle,
        local_app_data: &Path,
        prelogin_token: &str,
        handoff_event_name: Option<&str>,
    ) -> Option<Child> {
        let service = std::env::current_exe().ok()?;
        let install_root = service.parent().and_then(Path::parent)?;
        let host_ui = install_root.join("PiuLink.Host.exe");
        if !host_ui.is_file() {
            return None;
        }
        let mut extra_env: Vec<(&str, &OsStr)> = vec![
            ("LOCALAPPDATA", local_app_data.as_os_str()),
            ("PIULINK_PROFILE_LOCALAPPDATA", local_app_data.as_os_str()),
            ("PIULINK_PRELOGIN_ADMIN_TOKEN", OsStr::new(prelogin_token)),
        ];
        if let Some(event_name) = handoff_event_name {
            extra_env.push(("PIULINK_PRELOGIN_HANDOFF_EVENT", OsStr::new(event_name)));
        }
        match Child::start_ex(token, &host_ui, "--prelogin-bridge", "winsta0\\default", &extra_env) {
            Ok(bridge) => Some(bridge),
            Err(error) => {
                eprintln!("PiuLink service: could not start pre-login bridge ({error})");
                None
            }
        }
    }

    fn start_secure_input_helper(
        session: u32,
        id: &uuid::Uuid,
        user_token: &OwnedHandle,
        worker_process: &OwnedHandle,
        explicit_sid: Option<&str>,
    ) -> Option<Child> {
        let worker_pid = unsafe { GetProcessId(worker_process.as_raw_handle()) };
        if worker_pid == 0 {
            return None;
        }
        let sid = match explicit_sid {
            Some(s) => s.to_string(),
            None => match owned_vdd_broker::logon_sid(user_token) {
                Ok(sid) => sid,
                Err(error) => {
                    eprintln!("PiuLink service: could not read worker logon SID for secure input broker ({error})");
                    return None;
                }
            },
        };
        let sys_token = match system_session_token(session) {
            Ok(token) => token,
            Err(error) => {
                eprintln!("PiuLink service: could not create SYSTEM session token for secure input broker ({error})");
                return None;
            }
        };
        let service_exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                eprintln!("PiuLink service: could not locate service executable for secure input broker ({error})");
                return None;
            }
        };
        let args = format!("--secure-input-broker {id} {worker_pid} {sid}");
        // Windows rejects SendInput from a process that was created on winsta0\default
        // and later switched to Winlogon, even with a SYSTEM + TokenUIAccess token.
        // Launch the broker directly on the secure desktop so lock-screen input works.
        let winlogon = Child::start_executable_on_desktop(
            &sys_token,
            &service_exe,
            &args,
            "winsta0\\Winlogon",
        );
        match winlogon {
            Ok(helper) => Some(helper),
            Err(error) => {
                eprintln!(
                    "PiuLink service: could not start secure input broker on Winlogon desktop ({error}); falling back to default desktop"
                );
                match Child::start_executable(&sys_token, &service_exe, &args) {
                    Ok(helper) => Some(helper),
                    Err(error) => {
                        eprintln!(
                            "PiuLink service: could not start SYSTEM secure input broker ({error}); UAC/Winlogon prompts may block remote input"
                        );
                        None
                    }
                }
            }
        }
    }

    fn exited(&self) -> bool {
        let child = self.child.as_ref().unwrap();
        unsafe { WaitForSingleObject(child.process.as_raw_handle(), 0) != WAIT_TIMEOUT }
    }

    fn exit_code(&self) -> Option<u32> {
        let child = self.child.as_ref()?;
        let mut code = 0u32;
        if unsafe { GetExitCodeProcess(child.process.as_raw_handle(), &mut code) } != 0 {
            Some(code)
        } else {
            None
        }
    }

    fn user_autostart_explicitly_disabled(token: &OwnedHandle) -> bool {
        let mut env = null_mut();
        if unsafe { CreateEnvironmentBlock(&mut env, token.as_raw_handle(), 0) } == 0
            || env.is_null()
        {
            return false;
        }
        let environment = Environment(env);
        let Some(local_app_data) = extract_env_var(environment.0.cast(), "LOCALAPPDATA") else {
            return false;
        };
        let prefs_path = std::path::PathBuf::from(local_app_data)
            .join("PiuLink")
            .join("RustHost")
            .join("host-prefs.json");
        let Ok(raw) = std::fs::read_to_string(&prefs_path) else {
            return false;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return false;
        };
        val.get("autoStart").and_then(serde_json::Value::as_bool) == Some(false)
    }

    fn launch_tray_with_token(token: &OwnedHandle) -> io::Result<()> {
        if Self::user_autostart_explicitly_disabled(token) {
            return Ok(());
        }
        let service = std::env::current_exe()?;
        let install_root = service
            .parent()
            .and_then(Path::parent)
            .ok_or(io::ErrorKind::NotFound)?;
        // The UI runs with the signed-in user's token and owns its own lifetime.
        let executable = install_root.join("PiuLink.Host.exe");
        launch_in_session(token, &executable, "--sign-in", 0)?;
        Ok(())
    }

    fn launch_tray(&self) -> io::Result<()> {
        if self.prelogin {
            return Ok(());
        }
        Self::launch_tray_with_token(&self.token)
    }

    fn restart_secure_input_helper(&mut self) {
        drop(self.secure_input_helper.take());
        let explicit_sid = self.prelogin.then_some("S-1-5-18");
        let helper = match self.child.as_ref() {
            Some(child) => Self::start_secure_input_helper(
                self.session,
                &self.secure_input_id,
                &self.token,
                &child.process,
                explicit_sid,
            ),
            None => None,
        };
        self.secure_input_helper = helper;
    }

    fn check_prelogin_sign_in(&mut self) -> SignIn {
        if !self.prelogin {
            return SignIn::Unchanged;
        }
        let mut raw = null_mut();
        if unsafe { WTSQueryUserToken(self.session, &mut raw) } == 0 || raw.is_null() {
            return if self.user_signed_in { SignIn::Restart } else { SignIn::Unchanged };
        }
        let user_token = unsafe { OwnedHandle::from_raw_handle(raw) };
        let owner = owned_vdd_broker::user_sid(&user_token);
        let owner_matches = owner.is_ok_and(|sid| self.prelogin_owner.as_ref() == Some(&sid));
        let now = std::time::Instant::now();
        if owner_matches && !self.prelogin_stream_probe.due(now) {
            return SignIn::Unchanged;
        }
        if !self.user_signed_in && !self.prelogin_tray_retry.ready(now) {
            return SignIn::Unchanged;
        }
        let active_stream = if owner_matches {
            self.prelogin_stream_probe.record_probe(now);
            prelogin_worker_has_active_stream()
        } else {
            false
        };
        match decide_prelogin_sign_in(self.user_signed_in, owner_matches, active_stream) {
            PreloginSignInDecision::RestartIntoUserSession => {
                save_prelogin_local_app_data(&user_token);
                if let Some(handoff) = self.prelogin_handoff_event.as_ref() {
                    unsafe { SetEvent(handoff.as_raw_handle()) };
                }
                eprintln!(
                    "PiuLink service: active console user signed into session {} (owner_matches={owner_matches}, active_stream={active_stream}) — restarting pre-login SYSTEM worker into interactive user session",
                    self.session
                );
                return SignIn::Restart;
            }
            PreloginSignInDecision::KeepAdopted => {
                return SignIn::Unchanged;
            }
            PreloginSignInDecision::AdoptWhileStreaming => {}
        }
        if !self.prelogin_tray_retry.ready(now) {
            return SignIn::Unchanged;
        }
        save_prelogin_local_app_data(&user_token);
        eprintln!(
            "PiuLink service: active stream detected during sign-in on session {}; temporarily adopting pre-login worker and will switch to interactive user session once stream ends",
            self.session
        );
        // The pre-login broker was created on the logon screen's Winlogon desktop.
        // Re-create it after the session has actually signed in so it attaches to
        // the current Winlogon desktop instance before the next lock.
        if self.pending_broker_reanchor {
            self.pending_broker_reanchor = false;
            self.restart_secure_input_helper();
        }
        // Signal the pre-login WAN invite bridge to release TCP 48011 and stop polling
        // rendezvous for new offers, while keeping any active P2P tunnel alive across
        // the Winlogon -> user desktop sign-in transition so live streams do not freeze.
        if self.prelogin_bridge.is_some() {
            if let Some(handoff) = self.prelogin_handoff_event.as_ref() {
                unsafe { SetEvent(handoff.as_raw_handle()) };
                let exited = self.prelogin_bridge.as_ref().is_some_and(|bridge| unsafe {
                    WaitForSingleObject(bridge.process.as_raw_handle(), 1500) == WAIT_OBJECT_0
                });
                if exited {
                    drop(self.prelogin_bridge.take());
                } else {
                    eprintln!(
                        "PiuLink service: pre-login bridge still draining active session on handoff; deferring reap"
                    );
                }
            }
        }
        self.prelogin_bridge_state.clear();
        if let Err(error) = Self::launch_tray_with_token(&user_token) {
            if let Some(delay) = self.prelogin_tray_retry.record_failure(now) {
                eprintln!(
                    "PiuLink service: launch_tray_with_token(session={}) failed during prelogin adoption (attempt {}/{MAX_PRELOGIN_TRAY_RETRIES}, retrying in {} s): {error:#}",
                    self.session,
                    self.prelogin_tray_retry.failures,
                    delay.as_secs()
                );
                return SignIn::Unchanged;
            }
            eprintln!(
                "PiuLink service: launch_tray_with_token(session={}) exhausted after {MAX_PRELOGIN_TRAY_RETRIES} attempts; adopting session without tray: {error:#}",
                self.session
            );
            self.user_signed_in = true;
            return SignIn::Adopted;
        }
        self.prelogin_tray_retry.reset();
        self.prelogin_stream_probe.reset();
        self.user_signed_in = true;
        SignIn::Adopted
    }

    fn reap_exited_prelogin_bridge(&mut self) {
        let now = std::time::Instant::now();
        let exited = self.prelogin_bridge.as_ref().is_some_and(|bridge| {
            unsafe { WaitForSingleObject(bridge.process.as_raw_handle(), 0) != WAIT_TIMEOUT }
        });
        if self.prelogin_bridge.is_some() && !exited {
            self.prelogin_bridge_state.mark_alive(now);
        }
        if exited {
            let bridge_exit_code = self.prelogin_bridge.as_ref().and_then(|bridge| {
                let mut code = 0u32;
                (unsafe { GetExitCodeProcess(bridge.process.as_raw_handle(), &mut code) } != 0)
                    .then_some(code)
            });
            drop(self.prelogin_bridge.take());
            if let Some(delay) = self
                .prelogin_bridge_state
                .record_failure_with_code(now, bridge_exit_code)
            {
                if bridge_exit_code == Some(EXIT_ALREADY_RUNNING) {
                    eprintln!(
                        "PiuLink service: pre-login bridge exited — 检测到旧实例占用单实例锁（exit code 2），请检查残留 PiuLink.Host / piulink-stream-host 进程或执行 --exit (failure {}/{MAX_PRELOGIN_BRIDGE_FAILURES}); scheduling restart in {} s",
                        self.prelogin_bridge_state.failures,
                        delay.as_secs()
                    );
                } else {
                    eprintln!(
                        "PiuLink service: pre-login bridge exited unexpectedly (failure {}/{MAX_PRELOGIN_BRIDGE_FAILURES}); scheduling restart in {} s",
                        self.prelogin_bridge_state.failures,
                        delay.as_secs()
                    );
                }
            } else {
                eprintln!(
                    "PiuLink service: pre-login bridge hit consecutive failure circuit breaker ({}/{MAX_PRELOGIN_BRIDGE_FAILURES}); disabling further automatic restarts",
                    self.prelogin_bridge_state.failures
                );
            }
        }
        if self.prelogin
            && !self.user_signed_in
            && self.prelogin_bridge.is_none()
            && self.prelogin_bridge_state.should_restart(now)
        {
            if let (Some(local_app_data), Some(prelogin_token)) = (
                self.prelogin_local_app_data.as_deref(),
                self.prelogin_token.as_deref(),
            ) {
                let restarted = Self::start_prelogin_bridge(
                    &self.token,
                    local_app_data,
                    prelogin_token,
                    self.prelogin_handoff_event_name.as_deref(),
                );
                if restarted.is_some() {
                    self.prelogin_bridge_state.mark_started(now);
                } else if self.prelogin_bridge_state.record_failure(now).is_none() {
                    eprintln!(
                        "PiuLink service: pre-login bridge restart hit circuit breaker ({}/{MAX_PRELOGIN_BRIDGE_FAILURES}); disabling further automatic restarts",
                        self.prelogin_bridge_state.failures
                    );
                }
                self.prelogin_bridge = restarted;
            }
        }
    }
}

#[cfg(windows)]
impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.prelogin_bridge.take());
        let Some(child) = self.child.take() else {
            drop(self.secure_input_helper.take());
            drop(self.display_broker.take());
            return;
        };
        let mut code = 1;
        let exited = await_graceful_exit(
            || unsafe { SetEvent(self.stop_event.as_raw_handle()) != 0 },
            |ms| unsafe { WaitForSingleObject(child.process.as_raw_handle(), ms) == WAIT_OBJECT_0 },
        );
        let clean = exited
            && unsafe { GetExitCodeProcess(child.process.as_raw_handle(), &mut code) } != 0
            && code == 0;
        drop(child); // Reap the job, including any remaining capture or application processes.
        drop(self.secure_input_helper.take());
        drop(self.display_broker.take());
        if !clean && self.suppress_recovery {
            eprintln!(
                "PiuLink service: suppressing --recover-worker-state after consecutive fast worker exits"
            );
        } else if !clean {
            // Use the original account even if another console user is now active.
            let repair = if let Some(local_app_data) = self.prelogin_local_app_data.as_ref() {
                let extra_env = [
                    ("LOCALAPPDATA", local_app_data.as_os_str()),
                    ("PIULINK_PROFILE_LOCALAPPDATA", local_app_data.as_os_str()),
                ];
                std::env::current_exe()
                    .ok()
                    .map(|exe| exe.with_file_name("piulink-stream-host.exe"))
                    .and_then(|exe| {
                        Child::start_ex(
                            &self.token,
                            &exe,
                            "--recover-worker-state",
                            "winsta0\\Winlogon",
                            &extra_env,
                        )
                        .or_else(|_| {
                            Child::start_ex(
                                &self.token,
                                &exe,
                                "--recover-worker-state",
                                "winsta0\\default",
                                &extra_env,
                            )
                        })
                        .ok()
                    })
            } else {
                Child::start(&self.token, "--recover-worker-state").ok()
            };
            if let Some(repair) = repair {
                unsafe { WaitForSingleObject(repair.process.as_raw_handle(), 4000) };
            }
        }
    }
}
#[cfg(windows)]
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
#[cfg(windows)]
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
    // Keep the slow PnP/VDD startup self-check off the worker startup path: the
    // pre-login worker/broker must be ready immediately after reboot so the
    // lock screen is reachable even when a driver repair is needed.
    let _ = thread::Builder::new()
        .name("vdd-startup-heal".into())
        .spawn(|| {
            owned_vdd_broker::heal_failed_mttvdd_on_startup();
        });
    let mut worker: Option<Worker> = None;
    let mut worker_started_at: Option<std::time::Instant> = None;
    let mut start_failures: u32 = 0;
    let mut sign_in_restarts: u32 = 0;
    let mut log_suppressor = RepeatedLogSuppressor::default();
    let mut tray_session = None;
    let mut tray_watchdog = BridgeRestartState::default();
    let mut tray_check_at: Option<std::time::Instant> = None;
    let mut tray_circuit_logged = false;
    let mut session_debouncer = SessionChangeDebouncer::default();
    let mut retry = std::time::Instant::now();
    let allow_single_active_wts = ALLOW_SINGLE_ACTIVE_WTS.load(Ordering::Acquire);
    while !STOP.load(Ordering::Acquire) {
        let console = unsafe { WTSGetActiveConsoleSessionId() };
        let session = select_session_with_console_probe(
            console,
            allow_single_active_wts,
            session_has_user_token,
            enumerate_active_session,
        );
        if worker.is_some()
            && worker_started_at.is_some_and(|at| at.elapsed() >= HEALTHY_UPTIME_RESET)
        {
            start_failures = 0;
            sign_in_restarts = 0;
            if let Some(summary) = log_suppressor.reset() {
                eprintln!("{summary}");
            }
        }
        let now = std::time::Instant::now();
        if let Some((exited, worker_session, exit_code)) = worker.as_ref().and_then(|w| {
            let exited = w.exited();
            let session_changed =
                !exited && session_debouncer.should_teardown(w.session, session, now);
            (exited || session_changed)
                .then(|| (exited, w.session, exited.then(|| w.exit_code()).flatten()))
        }) {
            session_debouncer.reset();
            let healthy = worker_started_at.is_some_and(|at| at.elapsed() >= HEALTHY_UPTIME_RESET);
            if healthy || !exited {
                start_failures = 0;
            } else {
                start_failures = start_failures.saturating_add(1);
            }
            if let Some(w) = worker.as_mut() {
                w.suppress_recovery = exit_code == Some(EXIT_ALREADY_RUNNING)
                    || !should_run_worker_recovery(start_failures);
            }
            if !exited {
                eprintln!(
                    "Service: active console session changed away from worker session {worker_session} (now {session:?}) for >= {} s; recycling worker",
                    SESSION_CHANGE_GRACE.as_secs()
                );
            }
            worker.take();
            worker_started_at = None;
            let delay = if exited {
                let d = worker_exit_backoff(start_failures, exit_code);
                let msg = format_worker_exit_log(worker_session, exit_code, start_failures, d);
                let key = format!("worker-exit:{worker_session}:{exit_code:?}");
                if let Some(line) = log_suppressor.filter(&key, msg) {
                    eprintln!("{line}");
                }
                d
            } else {
                Duration::ZERO
            };
            retry = std::time::Instant::now() + delay;
        }
        if let Some(session) =
            session.filter(|_| worker.is_none() && std::time::Instant::now() >= retry)
        {
            // PiuLink Rust Host uses its dedicated 48984-49010 port block and can run
            // side-by-side with an independent Sunshine installation on 47984-48010.
            worker = match Worker::start(session) {
                Ok(started) => {
                    worker_started_at = Some(std::time::Instant::now());
                    reset_tray_watchdog_for_worker_restart(
                        &mut tray_session,
                        &mut tray_watchdog,
                        &mut tray_check_at,
                        &mut tray_circuit_logged,
                    );
                    if should_run_worker_recovery(start_failures) {
                        let _ = thread::Builder::new()
                            .name("vdd-session-heal".into())
                            .spawn(owned_vdd_broker::heal_failed_mttvdd_on_startup);
                    } else {
                        eprintln!(
                            "Service: suppressing vdd-session-heal after {start_failures} consecutive fast worker failures"
                        );
                    }
                    Some(started)
                }
                Err(error) => {
                    start_failures = start_failures.saturating_add(1);
                    let delay = worker_restart_backoff(start_failures);
                    let msg = format!(
                        "Service: Worker::start(session={session}) failed (retrying in {} s): {error:#}",
                        delay.as_secs()
                    );
                    let key = format!("worker-start:{session}:{:?}", error.kind());
                    if let Some(line) = log_suppressor.filter(&key, msg) {
                        eprintln!("{line}");
                    }
                    retry = std::time::Instant::now() + delay;
                    None
                }
            };
        }
        if let Some(active) = worker.as_mut() {
            active.reap_exited_prelogin_bridge();
            match active.check_prelogin_sign_in() {
                SignIn::Restart => {
                    worker.take();
                    worker_started_at = None;
                    session_debouncer.reset();
                    reset_tray_watchdog_for_worker_restart(
                        &mut tray_session,
                        &mut tray_watchdog,
                        &mut tray_check_at,
                        &mut tray_circuit_logged,
                    );
                    sign_in_restarts = sign_in_restarts.saturating_add(1);
                    let delay = Duration::from_secs(match sign_in_restarts {
                        1 => 1,
                        2 => 3,
                        3 => 5,
                        _ => 10,
                    });
                    retry = std::time::Instant::now() + delay;
                    thread::sleep(Duration::from_millis(250));
                    continue;
                }
                SignIn::Adopted => {
                    tray_session = Some(active.session);
                    let now = std::time::Instant::now();
                    tray_watchdog.clear();
                    tray_watchdog.mark_started(now);
                    tray_check_at = Some(now);
                    tray_circuit_logged = false;
                }
                SignIn::Unchanged if !active.prelogin && Some(active.session) != tray_session => {
                    tray_session = Some(active.session);
                    let now = std::time::Instant::now();
                    tray_watchdog.clear();
                    tray_check_at = Some(now);
                    tray_circuit_logged = false;
                    if is_host_tray_running_in_session(active.session) == Some(true) {
                        tray_watchdog.mark_started(now);
                    } else {
                        match active.launch_tray() {
                            Ok(()) => tray_watchdog.mark_started(now),
                            Err(error) => {
                                let delay = tray_watchdog.record_failure(now);
                                eprintln!(
                                    "Service: launch_tray(session={}) failed (retry={delay:?}): {error:#}",
                                    active.session
                                );
                            }
                        }
                    }
                }
                SignIn::Unchanged if !active.prelogin && Some(active.session) == tray_session => {
                    let now = std::time::Instant::now();
                    let due = tray_check_at.is_none_or(|at| {
                        now.saturating_duration_since(at) >= TRAY_HEALTH_CHECK_INTERVAL
                    });
                    if due {
                        tray_check_at = Some(now);
                        if Worker::user_autostart_explicitly_disabled(&active.token) {
                            tray_watchdog.clear();
                            tray_circuit_logged = false;
                        } else if let Some(running) = is_host_tray_running_in_session(active.session) {
                            if running {
                                if tray_circuit_logged {
                                    tray_watchdog.clear();
                                    tray_watchdog.mark_started(now);
                                    tray_circuit_logged = false;
                                } else {
                                    tray_watchdog.mark_alive(now);
                                }
                            } else if !tray_circuit_logged
                                && (tray_watchdog.retry_at.is_none()
                                    || tray_watchdog.should_restart(now))
                            {
                                match tray_watchdog.record_failure(now) {
                                    Some(delay) => {
                                        eprintln!(
                                            "Service: PiuLink.Host.exe not running in session {} — relaunching (attempt={}, next backoff={}s)",
                                            active.session,
                                            tray_watchdog.failures,
                                            delay.as_secs()
                                        );
                                        if let Err(error) = active.launch_tray() {
                                            eprintln!(
                                                "Service: watchdog launch_tray(session={}) failed: {error:#}",
                                                active.session
                                            );
                                        }
                                    }
                                    None => {
                                        tray_circuit_logged = true;
                                        eprintln!(
                                            "Service: PiuLink.Host.exe watchdog circuit breaker tripped after {} restarts in session {}",
                                            tray_watchdog.failures, active.session
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                SignIn::Unchanged => {}
            }
        }
        thread::sleep(Duration::from_millis(250));
    }
    report(SERVICE_STOP_PENDING, 0, GRACEFUL_STOP_MS + 15_000);
    drop(worker);
    report(SERVICE_STOPPED, 0, 0);
}
#[cfg(windows)]
fn main() -> io::Result<()> {
    init_crash_log();
    unsafe { SetUnhandledExceptionFilter(Some(unhandled_exception_filter)) };
    let cli_args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if cli_args.len() == 4 && cli_args[0] == "--secure-input-broker" {
        let id = cli_args[1].to_string_lossy();
        let worker_pid: u32 = cli_args[2]
            .to_string_lossy()
            .parse()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid worker pid"))?;
        let logon_sid = cli_args[3].to_string_lossy();
        return secure_input_broker::run_broker(&id, worker_pid, &logon_sid);
    }
    if cli_args
        .first()
        .is_some_and(|arg| arg == "--check-sunshine-conflict")
    {
        println!("clear");
        return Ok(());
    }
    ALLOW_SINGLE_ACTIVE_WTS.store(
        std::env::args_os()
            .skip(1)
            .any(|arg| arg == "--allow-single-active-wts"),
        Ordering::Release,
    );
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

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: u32, state: WTS_CONNECTSTATE_CLASS) -> WTS_SESSION_INFOW {
        WTS_SESSION_INFOW {
            SessionId: id,
            pWinStationName: null_mut(),
            State: state,
        }
    }

    #[test]
    fn desktop_policy_list_can_launch_a_child_after_the_builder_returns() {
        let mut attributes = ProcThreadAttrList::desktop_app_breakaway().expect("desktop policy");
        let app = std::env::current_exe().unwrap();
        let app_name = wide(app.as_os_str());
        let mut args = wide(OsStr::new(&format!("\"{}\" --help", app.display())));
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW { cb: size_of::<STARTUPINFOEXW>() as u32, ..Default::default() },
            lpAttributeList: attributes.as_mut_ptr(),
        };
        let mut info = PROCESS_INFORMATION::default();
        unsafe {
            checked(CreateProcessW(app_name.as_ptr(), args.as_mut_ptr(), null(), null(), 0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW, null(), null(),
                (&startup as *const STARTUPINFOEXW).cast(), &mut info)).unwrap();
            let process = OwnedHandle::from_raw_handle(info.hProcess);
            let _thread = OwnedHandle::from_raw_handle(info.hThread);
            assert_eq!(WaitForSingleObject(process.as_raw_handle(), 5000), WAIT_OBJECT_0);
            let mut code = 1;
            checked(GetExitCodeProcess(process.as_raw_handle(), &mut code)).unwrap();
            assert_eq!(code, 0);
        }
    }

    #[test]
    fn attached_console_never_uses_the_fallback() {
        assert_eq!(
            select_session(3, true, || panic!("WTS fallback used")),
            Some(3)
        );
        assert_eq!(
            select_session(3, false, || panic!("WTS fallback used")),
            Some(3)
        );
    }

    #[test]
    fn no_console_requires_opt_in_and_zero_is_never_interactive() {
        assert_eq!(
            select_session(u32::MAX, false, || panic!("WTS fallback used")),
            None
        );
        assert_eq!(
            select_session(0, true, || panic!("WTS fallback used")),
            None
        );
    }

    #[test]
    fn fallback_uses_only_the_unique_active_nonzero_session() {
        let sessions = [
            session(0, WTSActive),
            session(u32::MAX, WTSActive),
            session(2, WTSDisconnected),
            session(3, WTSConnected),
            session(4, WTSListen),
            session(1, WTSActive),
        ];
        assert_eq!(
            select_session(u32::MAX, true, || unique_active_session(&sessions)),
            Some(1)
        );
        assert_eq!(unique_active_session(&sessions[..5]), None);
    }

    #[test]
    fn fallback_refuses_ambiguous_or_unavailable_sessions() {
        let sessions = [session(2, WTSActive), session(1, WTSActive)];
        assert_eq!(
            select_session(u32::MAX, true, || unique_active_session(&sessions)),
            None
        );
        assert_eq!(select_session(u32::MAX, true, || None), None);
    }

    #[test]
    fn empty_console_session_falls_back_to_unique_active_rdp_session() {
        let sessions = [
            session(0, WTSActive),
            session(3, WTSConnected),
            session(1, WTSActive),
        ];
        assert_eq!(
            select_session_with_console_probe(3, true, |_| false, || unique_active_session(&sessions)),
            Some(1)
        );
        // When the console session already has a signed-in user token, keep using it.
        assert_eq!(
            select_session_with_console_probe(3, true, |_| true, || panic!("WTS fallback used")),
            Some(3)
        );
        // Without opt-in, never invoke fallback even if the console session has no user token.
        assert_eq!(
            select_session_with_console_probe(3, false, |_| false, || panic!("WTS fallback used")),
            Some(3)
        );
        // When no unique active user session exists, keep the console session for prelogin.
        assert_eq!(
            select_session_with_console_probe(3, true, |_| false, || None),
            Some(3)
        );
    }

    #[test]
    fn prelogin_profile_write_deduplicates_unchanged_content() {
        let dir = tempfile::tempdir().unwrap();
        let record = dir.path().join("PiuLink").join("prelogin-profile.txt");
        let first = "S-1-5-21-1\nC:\\Users\\Alice\\AppData\\Local";
        let second = "S-1-5-21-2\nC:\\Users\\Bob\\AppData\\Local";
        assert!(write_prelogin_profile_if_changed(&record, first).unwrap());
        assert!(!write_prelogin_profile_if_changed(&record, first).unwrap());
        assert!(write_prelogin_profile_if_changed(&record, second).unwrap());
        assert_eq!(std::fs::read_to_string(&record).unwrap(), second);
    }

    #[test]
    fn prelogin_tray_retry_backs_off_and_stops_at_limit() {
        let mut retry = PreloginTrayRetry::default();
        let t0 = std::time::Instant::now();
        assert!(retry.ready(t0));

        assert_eq!(retry.record_failure(t0), Some(Duration::from_secs(5)));
        assert!(!retry.ready(t0 + Duration::from_secs(4)));
        assert!(retry.ready(t0 + Duration::from_secs(5)));

        let t1 = t0 + Duration::from_secs(5);
        assert_eq!(retry.record_failure(t1), Some(Duration::from_secs(15)));
        assert!(!retry.ready(t1 + Duration::from_secs(14)));
        assert!(retry.ready(t1 + Duration::from_secs(15)));

        let t2 = t1 + Duration::from_secs(15);
        assert_eq!(retry.record_failure(t2), Some(Duration::from_secs(30)));
        assert!(!retry.ready(t2 + Duration::from_secs(29)));
        assert!(retry.ready(t2 + Duration::from_secs(30)));

        let t3 = t2 + Duration::from_secs(30);
        assert_eq!(retry.record_failure(t3), None);
        assert_eq!(retry.failures, MAX_PRELOGIN_TRAY_RETRIES);
    }

    #[test]
    fn worker_exit_code_2_uses_longer_backoff_and_clear_diagnostic() {
        assert_eq!(
            worker_exit_backoff(0, Some(EXIT_ALREADY_RUNNING)),
            Duration::from_secs(30)
        );
        assert_eq!(
            worker_exit_backoff(1, Some(EXIT_ALREADY_RUNNING)),
            Duration::from_secs(30)
        );
        assert_eq!(
            worker_exit_backoff(2, Some(EXIT_ALREADY_RUNNING)),
            Duration::from_secs(60)
        );
        assert_eq!(
            worker_exit_backoff(3, Some(EXIT_ALREADY_RUNNING)),
            Duration::from_secs(120)
        );
        assert_eq!(
            worker_exit_backoff(10, Some(EXIT_ALREADY_RUNNING)),
            Duration::from_secs(120)
        );
        assert_eq!(worker_exit_backoff(1, Some(1)), Duration::from_secs(5));
        assert_eq!(worker_exit_backoff(2, None), Duration::from_secs(10));

        let msg = format_worker_exit_log(1, Some(EXIT_ALREADY_RUNNING), 1, Duration::from_secs(30));
        assert!(msg.contains("检测到旧实例占用单实例锁（exit code 2）"));
        assert!(msg.contains("PiuLink.Host / piulink-stream-host"));
        assert!(msg.contains("--exit"));

        let other = format_worker_exit_log(1, Some(1), 1, Duration::from_secs(5));
        assert!(other.contains("code=1"));
        assert!(!other.contains("单实例锁"));
    }

    #[test]
    fn worker_restart_backoff_and_recovery_suppression() {
        assert_eq!(worker_restart_backoff(0), Duration::from_secs(5));
        assert_eq!(worker_restart_backoff(1), Duration::from_secs(5));
        assert_eq!(worker_restart_backoff(2), Duration::from_secs(10));
        assert_eq!(worker_restart_backoff(3), Duration::from_secs(20));
        assert_eq!(worker_restart_backoff(4), Duration::from_secs(40));
        assert_eq!(worker_restart_backoff(5), Duration::from_secs(60));
        assert_eq!(worker_restart_backoff(99), Duration::from_secs(60));

        assert!(should_run_worker_recovery(0));
        assert!(should_run_worker_recovery(1));
        assert!(should_run_worker_recovery(2));
        assert!(!should_run_worker_recovery(3));
        assert!(!should_run_worker_recovery(4));
    }

    #[test]
    fn repeated_log_suppressor_deduplicates_and_summarizes() {
        let mut s = RepeatedLogSuppressor::default();
        assert_eq!(s.filter("key-a", "err A #1".into()), Some("err A #1".into()));
        for i in 2..=REPEATED_LOG_SUMMARY_INTERVAL {
            assert_eq!(s.filter("key-a", format!("err A #{i}")), None);
        }
        let summary = s
            .filter("key-a", "err A #11".into())
            .expect("summary expected");
        assert!(summary.contains("repeated 10 additional times"));
        let next = s
            .filter("key-b", "err B".into())
            .expect("new message expected");
        assert!(next.contains("suppressed 10x"));
        assert!(next.contains("err B"));
        assert_eq!(s.reset(), None);
    }

    #[test]
    fn prelogin_sign_in_restarts_into_user_session_unless_streaming() {
        // Normal reboot + local login (no active stream): immediately switch out of SYSTEM session.
        assert_eq!(
            decide_prelogin_sign_in(false, true, false),
            PreloginSignInDecision::RestartIntoUserSession
        );
        // Remote unlock (active stream): adopt temporarily so the live stream does not freeze.
        assert_eq!(
            decide_prelogin_sign_in(false, true, true),
            PreloginSignInDecision::AdoptWhileStreaming
        );
        // While remote-unlock stream is still active: keep adopted.
        assert_eq!(
            decide_prelogin_sign_in(true, true, true),
            PreloginSignInDecision::KeepAdopted
        );
        // Once remote-unlock stream ends: restart into interactive user session.
        assert_eq!(
            decide_prelogin_sign_in(true, true, false),
            PreloginSignInDecision::RestartIntoUserSession
        );
        // Different user signed in: always restart immediately.
        assert_eq!(
            decide_prelogin_sign_in(false, false, true),
            PreloginSignInDecision::RestartIntoUserSession
        );
    }

    #[test]
    fn serverinfo_active_stream_parser_detects_busy_and_idle() {
        assert!(!parse_serverinfo_active_stream(
            "<root><currentgame>0</currentgame><state>SUNSHINE_SERVER_FREE</state></root>"
        ));
        assert!(parse_serverinfo_active_stream(
            "<root><currentgame>881448767</currentgame><state>SUNSHINE_SERVER_BUSY</state></root>"
        ));
        assert!(parse_serverinfo_active_stream("<currentgame>1</currentgame>"));
        assert!(!parse_serverinfo_active_stream(""));
    }

    #[test]
    fn session_change_debouncer_ignores_transient_console_drops_and_tears_down_after_grace() {
        let mut debouncer = SessionChangeDebouncer::default();
        let t0 = std::time::Instant::now();

        // Transient 0xFFFFFFFF -> None for 2.5s must not kill the worker.
        assert!(!debouncer.should_teardown(1, None, t0));
        assert!(!debouncer.should_teardown(1, None, t0 + Duration::from_millis(2500)));

        // Console returns to session 1 before grace expires -> resets timer.
        assert!(!debouncer.should_teardown(1, Some(1), t0 + Duration::from_millis(2600)));

        // A second transient drop starts a fresh grace window.
        let t1 = t0 + Duration::from_secs(5);
        assert!(!debouncer.should_teardown(1, Some(2), t1));
        assert!(!debouncer.should_teardown(1, Some(2), t1 + Duration::from_millis(2999)));
        assert!(debouncer.should_teardown(1, Some(2), t1 + SESSION_CHANGE_GRACE));
    }

    #[test]
    fn prelogin_stream_probe_backs_off_exponentially_up_to_cap() {
        let mut probe = PreloginStreamProbeBackoff::default();
        let t0 = std::time::Instant::now();
        assert!(probe.due(t0));

        assert_eq!(probe.record_probe(t0), Duration::from_millis(250));
        assert!(!probe.due(t0 + Duration::from_millis(249)));
        assert!(probe.due(t0 + Duration::from_millis(250)));

        let t1 = t0 + Duration::from_millis(250);
        assert_eq!(probe.record_probe(t1), Duration::from_millis(500));
        let t2 = t1 + Duration::from_millis(500);
        assert_eq!(probe.record_probe(t2), Duration::from_secs(1));
        let t3 = t2 + Duration::from_secs(1);
        assert_eq!(probe.record_probe(t3), Duration::from_secs(2));
        let t4 = t3 + Duration::from_secs(2);
        assert_eq!(probe.record_probe(t4), Duration::from_secs(4));
        let t5 = t4 + Duration::from_secs(4);
        assert_eq!(probe.record_probe(t5), Duration::from_secs(5));
        let t6 = t5 + Duration::from_secs(5);
        assert_eq!(probe.record_probe(t6), Duration::from_secs(5));

        probe.reset();
        assert!(probe.due(t6));
        assert_eq!(probe.record_probe(t6), Duration::from_millis(250));
    }

    #[test]
    fn prelogin_bridge_backoff_circuit_breaker_and_healthy_reset() {
        let mut state = BridgeRestartState::default();
        let t0 = std::time::Instant::now();

        assert_eq!(state.record_failure(t0), Some(Duration::from_secs(3)));
        assert!(!state.should_restart(t0 + Duration::from_secs(2)));
        assert!(state.should_restart(t0 + Duration::from_secs(3)));

        let t1 = t0 + Duration::from_secs(3);
        assert_eq!(state.record_failure(t1), Some(Duration::from_secs(6)));

        let t2 = t1 + Duration::from_secs(6);
        assert_eq!(state.record_failure(t2), Some(Duration::from_secs(15)));

        let t3 = t2 + Duration::from_secs(15);
        assert_eq!(state.record_failure(t3), Some(Duration::from_secs(30)));

        let t4 = t3 + Duration::from_secs(30);
        assert_eq!(state.record_failure(t4), None);
        assert_eq!(state.failures, MAX_PRELOGIN_BRIDGE_FAILURES);
        assert!(!state.should_restart(t4 + Duration::from_secs(3600)));

        // Surviving past HEALTHY_UPTIME_RESET (confirmed alive) resets consecutive failure count.
        let mut healthy_state = BridgeRestartState::default();
        healthy_state.record_failure(t0);
        healthy_state.record_failure(t0 + Duration::from_secs(3));
        healthy_state.mark_started(t0 + Duration::from_secs(10));
        let later = t0 + Duration::from_secs(10) + HEALTHY_UPTIME_RESET;
        healthy_state.mark_alive(later);
        assert_eq!(healthy_state.failures, 0);
        assert_eq!(healthy_state.record_failure(later), Some(Duration::from_secs(3)));
        assert_eq!(healthy_state.failures, 1);

        // B306-2: A short-lived process observed alive at t=10s and missing at t=20s must NOT
        // be treated as having survived 20s (>= HEALTHY_UPTIME_RESET); failure count must grow.
        let mut sampled_state = BridgeRestartState::default();
        sampled_state.mark_started(t0);
        sampled_state.mark_alive(t0 + Duration::from_secs(10));
        assert_eq!(sampled_state.record_failure(t0 + Duration::from_secs(20)), Some(Duration::from_secs(3)));
        assert_eq!(sampled_state.failures, 1);
        sampled_state.mark_started(t0 + Duration::from_secs(23));
        sampled_state.mark_alive(t0 + Duration::from_secs(33));
        assert_eq!(sampled_state.record_failure(t0 + Duration::from_secs(43)), Some(Duration::from_secs(6)));
        assert_eq!(sampled_state.failures, 2);

        // B306-2: Worker restart in the same session resets tray_session and watchdog circuit breaker.
        let mut tray_session = Some(1u32);
        let mut tray_watchdog = BridgeRestartState::default();
        let mut tray_check_at = Some(t0);
        let mut tray_circuit_logged = true;
        for step in 0..MAX_PRELOGIN_BRIDGE_FAILURES {
            tray_watchdog.record_failure(t0 + Duration::from_secs(step as u64));
        }
        assert_eq!(tray_watchdog.failures, MAX_PRELOGIN_BRIDGE_FAILURES);
        reset_tray_watchdog_for_worker_restart(
            &mut tray_session,
            &mut tray_watchdog,
            &mut tray_check_at,
            &mut tray_circuit_logged,
        );
        assert_eq!(tray_session, None);
        assert_eq!(tray_watchdog.failures, 0);
        assert!(tray_watchdog.retry_at.is_none());
        assert!(tray_check_at.is_none());
        assert!(!tray_circuit_logged);
    }

    #[test]
    fn no_reparse_open_and_hardlink_rejection_work() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-svc-log-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("log.txt");
        let f = open_regular_file_no_reparse(&target, FILE_APPEND_DATA, OPEN_ALWAYS).unwrap();
        drop(f);
        let hard = dir.join("hard.txt");
        std::fs::hard_link(&target, &hard).unwrap();
        let err = open_regular_file_no_reparse(&target, FILE_APPEND_DATA, OPEN_ALWAYS).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
