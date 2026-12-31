use std::{
    env,
    ffi::c_void,
    fs,
    io,
    mem::size_of,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command as ProcessCommand,
    ptr::{null, null_mut},
    sync::Mutex,
    thread,
    time::Duration,
};

use windows_sys::Win32::{
    Devices::{DeviceAndDriverInstallation::*, Properties::*},
    Foundation::*,
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, TokenLogonSid, TokenUser, SECURITY_ATTRIBUTES, TOKEN_GROUPS, TOKEN_USER,
    },
    Storage::FileSystem::{
        ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
        FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_WRITE_DATA, PIPE_ACCESS_DUPLEX, READ_CONTROL,
        SYNCHRONIZE,
    },
    System::{
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
            PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT,
        },
        Threading::{
            CreateEventW, GetProcessId, ResetEvent, SetEvent, WaitForMultipleObjects,
            WaitForSingleObject, INFINITE,
        },
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
    },
};

const INSTANCE: &str = r"ROOT\DISPLAY\PIULINK";
const HARDWARE_ID: &str = r"ROOT\MttVDD";
const FRIENDLY_NAME: &str = "PiuLink Virtual Display";
const IO_TIMEOUT_MS: u32 = 1_000;
const REFUSED: [u8; 2] = [1, 0];
const BUSY: [u8; 2] = [1, 1];

fn program_data_piulink_dir() -> PathBuf {
    let base = env::var_os("ProgramData")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    base.join("PiuLink")
}

fn lease_marker_path() -> PathBuf {
    program_data_piulink_dir().join("owned-vdd-lease.marker")
}

fn idle_disabled_marker_path() -> PathBuf {
    program_data_piulink_dir().join("owned-vdd-idle-disabled.marker")
}

fn write_marker(path: &Path) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, b"1");
}

fn update_lease_marker(path: &Path, request: Command, before: DeviceState, after: DeviceState) {
    match request {
        Command::Enable if before == DeviceState::Disabled => {
            write_marker(path);
        }
        Command::Disable => {
            let _ = fs::remove_file(path);
        }
        _ => {}
    }
    if matches!(after, DeviceState::Absent | DeviceState::Disabled) {
        let _ = fs::remove_file(path);
    }
}

fn update_idle_disabled_marker(path: &Path, request: Command, after: DeviceState) {
    match (request, after) {
        (Command::Disable, DeviceState::Disabled) => {
            write_marker(path);
        }
        (Command::Enable, DeviceState::Started) | (_, DeviceState::Absent) => {
            let _ = fs::remove_file(path);
        }
        _ => {}
    }
}

// An earlier worker may still be completing a system Configuration Manager
// call when the supervisor switches desktops or restarts that worker.
static DEVICE_OPERATION: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Status,
    Enable,
    Disable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum DeviceState {
    Absent = 0,
    Disabled = 1,
    Started = 2,
    Unhealthy = 3,
}

impl Command {
    fn parse(request: &[u8]) -> Option<Self> {
        match request {
            [0] => Some(Self::Status),
            [1] => Some(Self::Enable),
            [2] => Some(Self::Disable),
            _ => None,
        }
    }

    fn change_from(self, state: DeviceState) -> Result<Option<bool>, ()> {
        use Command::*;
        use DeviceState::*;
        match (self, state) {
            (Status, _) | (Enable, Started) | (Disable, Disabled) => Ok(None),
            (Enable, Disabled) => Ok(Some(true)),
            (Disable, Started) => Ok(Some(false)),
            _ => Err(()),
        }
    }
}

fn win_check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn has_allowed_hardware_id(ids: &[u16]) -> bool {
    let Some(ids) = ids.strip_suffix(&[0, 0]) else {
        return false;
    };
    ids.split(|&unit| unit == 0)
        .any(|id| String::from_utf16(id).is_ok_and(|id| id.eq_ignore_ascii_case(HARDWARE_ID)))
}

fn owns_properties(ids: &[u16], name: &[u16]) -> bool {
    has_allowed_hardware_id(ids)
        && name.strip_suffix(&[0]).is_some_and(|name| {
            name.iter()
                .copied()
                .eq(FRIENDLY_NAME.bytes().map(u16::from))
        })
}

fn property<'a>(
    device: u32,
    key: &DEVPROPKEY,
    expected_type: DEVPROPTYPE,
    buffer: &'a mut [u16],
) -> Option<&'a [u16]> {
    let mut bytes = size_of_val(buffer) as u32;
    let mut value_type = 0;
    let result = unsafe {
        CM_Get_DevNode_PropertyW(
            device,
            key,
            &mut value_type,
            buffer.as_mut_ptr().cast(),
            &mut bytes,
            0,
        )
    };
    if result != CR_SUCCESS || value_type != expected_type || bytes % 2 != 0 {
        return None;
    }
    buffer.get(..bytes as usize / size_of::<u16>())
}

fn classify_status(flags: u32, problem: u32) -> DeviceState {
    match (flags & DN_STARTED != 0, problem) {
        (true, 0) => DeviceState::Started,
        (false, CM_PROB_DISABLED) => DeviceState::Disabled,
        _ => DeviceState::Unhealthy,
    }
}

fn inspect_devnode_status(device: u32) -> (Option<u32>, DeviceState) {
    let mut flags = 0;
    let mut problem = 0;
    let result = unsafe { CM_Get_DevNode_Status(&mut flags, &mut problem, device, 0) };
    if result != CR_SUCCESS {
        return (None, DeviceState::Unhealthy);
    }
    (Some(device), classify_status(flags, problem))
}

fn inspect_with_instance() -> (Option<u32>, Option<String>, DeviceState) {
    let mut device = 0;
    let instance = wide(INSTANCE);
    match unsafe { CM_Locate_DevNodeW(&mut device, instance.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) } {
        CR_SUCCESS => {
            let mut ids = [0; 256];
            let mut name = [0; 128];
            let owned = property(
                device,
                &DEVPKEY_Device_HardwareIds,
                DEVPROP_TYPE_STRING_LIST,
                &mut ids,
            )
            .zip(property(
                device,
                &DEVPKEY_Device_FriendlyName,
                DEVPROP_TYPE_STRING,
                &mut name,
            ))
            .is_some_and(|(ids, name)| owns_properties(ids, name));
            if !owned {
                return (None, None, DeviceState::Unhealthy);
            }
            let (dev, state) = inspect_devnode_status(device);
            return (dev, Some(INSTANCE.to_string()), state);
        }
        CR_NO_SUCH_DEVNODE => {}
        _ => return (None, None, DeviceState::Unhealthy),
    }

    // Fallback: allow-listed user-installed MikeTheTech Virtual Display Driver
    // under ROOT\DISPLAY\<4-hex> whose HardwareID matches ROOT\MttVDD.
    for index in 0u32..32 {
        let candidate_str = format!(r"ROOT\DISPLAY\{index:04X}");
        let candidate = wide(&candidate_str);
        let mut dev = 0;
        if unsafe { CM_Locate_DevNodeW(&mut dev, candidate.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) }
            != CR_SUCCESS
        {
            continue;
        }
        let mut ids = [0; 256];
        let is_mttvdd = property(
            dev,
            &DEVPKEY_Device_HardwareIds,
            DEVPROP_TYPE_STRING_LIST,
            &mut ids,
        )
        .is_some_and(has_allowed_hardware_id);
        if is_mttvdd {
            let (d, state) = inspect_devnode_status(dev);
            return (d, Some(candidate_str), state);
        }
    }
    (None, None, DeviceState::Absent)
}

fn inspect() -> (Option<u32>, DeviceState) {
    let (dev, _, state) = inspect_with_instance();
    (dev, state)
}

fn locate_phantom_mttvdd() -> Option<String> {
    let mut candidates = Vec::with_capacity(33);
    candidates.push(INSTANCE.to_string());
    for index in 0u32..32 {
        candidates.push(format!(r"ROOT\DISPLAY\{index:04X}"));
    }
    for candidate_str in candidates {
        let candidate = wide(&candidate_str);
        let mut dev = 0;
        if unsafe { CM_Locate_DevNodeW(&mut dev, candidate.as_ptr(), CM_LOCATE_DEVNODE_PHANTOM) }
            != CR_SUCCESS
        {
            continue;
        }
        let mut ids = [0; 256];
        let is_mttvdd = property(
            dev,
            &DEVPKEY_Device_HardwareIds,
            DEVPROP_TYPE_STRING_LIST,
            &mut ids,
        )
        .is_some_and(has_allowed_hardware_id);
        if is_mttvdd {
            return Some(candidate_str);
        }
    }
    None
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn resolve_pnputil_path() -> Option<PathBuf> {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    let sys_dir = if len > 0 && (len as usize) < buf.len() {
        PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]))
    } else {
        let root = env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        PathBuf::from(root).join("System32")
    };
    let candidate = sys_dir.join("pnputil.exe");
    candidate.is_file().then_some(candidate)
}

fn find_driver_store_vdd_inf_in(repo_dir: &Path, want_arm64: bool) -> Option<PathBuf> {
    let entries = fs::read_dir(repo_dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let dname = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !dname.starts_with("mttvdd.inf_") {
            continue;
        }
        let arch_matches = if want_arm64 {
            dname.contains("_arm64_")
        } else {
            dname.contains("_amd64_")
        };
        if !arch_matches {
            continue;
        }
        if let Ok(files) = fs::read_dir(&p) {
            for f in files.flatten() {
                let fp = f.path();
                if fp.is_file()
                    && f.file_name()
                        .to_string_lossy()
                        .eq_ignore_ascii_case("mttvdd.inf")
                {
                    return Some(fp);
                }
            }
        }
    }
    None
}

fn is_reparse_path(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(true)
        || {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::Storage::FileSystem::{
                GetFileAttributesW, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
            };
            let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            let attrs = unsafe { GetFileAttributesW(w.as_ptr()) };
            attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        }
}

fn path_writable_by_untrusted_principal(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{
        CreateWellKnownSid, EqualSid, GetAce, GetAclInformation, WinAuthenticatedUserSid,
        WinBuiltinAdministratorsSid, WinBuiltinUsersSid, WinLocalSystemSid, WinWorldSid,
        ACCESS_ALLOWED_ACE, ACCESS_DENIED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION,
        AclSizeInformation, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, PSID,
    };

    const WRITE_MASK: u32 = 0x4000_0000 // GENERIC_WRITE
        | 0x1000_0000 // GENERIC_ALL
        | 0x0008_0000 // WRITE_OWNER
        | 0x0004_0000 // WRITE_DAC
        | 0x0001_0000 // DELETE
        | 0x0000_0040 // FILE_DELETE_CHILD
        | 0x0000_0002 // FILE_WRITE_DATA / FILE_ADD_FILE
        | 0x0000_0004 // FILE_APPEND_DATA / FILE_ADD_SUBDIRECTORY
        | 0x0000_0100; // FILE_WRITE_ATTRIBUTES
    const READ_EXEC_MASK: u32 =
        0x8000_0000 | 0x2000_0000 | 0x1000_0000 | 0x0000_0001 | 0x0000_0020;
    const INHERIT_ONLY_ACE: u8 = 0x08;

    let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut owner: PSID = null_mut();
    let mut dacl: *mut ACL = null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    let status = unsafe {
        GetNamedSecurityInfoW(
            w.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut sd,
        )
    };
    if status != ERROR_SUCCESS {
        return true;
    }
    struct SdGuard(PSECURITY_DESCRIPTOR);
    impl Drop for SdGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { LocalFree(self.0 as HLOCAL) };
            }
        }
    }
    let _sd_guard = SdGuard(sd);
    if dacl.is_null() || owner.is_null() {
        return true;
    }
    let make_well_known_sid = |well_known| -> Option<Vec<u8>> {
        let mut size = 68u32;
        let mut buf = vec![0u8; size as usize];
        if unsafe { CreateWellKnownSid(well_known, null_mut(), buf.as_mut_ptr().cast(), &mut size) }
            != 0
        {
            Some(buf)
        } else {
            None
        }
    };
    let world_sid = make_well_known_sid(WinWorldSid);
    let mut untrusted_sids: Vec<Vec<u8>> = Vec::new();
    if let Some(s) = world_sid.clone() {
        untrusted_sids.push(s);
    }
    for well_known in [WinBuiltinUsersSid, WinAuthenticatedUserSid] {
        if let Some(s) = make_well_known_sid(well_known) {
            untrusted_sids.push(s);
        }
    }
    if untrusted_sids.is_empty() {
        return true;
    }
    let trusted_sids: Vec<Vec<u8>> = [WinLocalSystemSid, WinBuiltinAdministratorsSid]
        .into_iter()
        .filter_map(make_well_known_sid)
        .collect();
    // NT SERVICE\TrustedInstaller: S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464
    #[repr(C)]
    struct Sid6 {
        revision: u8,
        sub_authority_count: u8,
        identifier_authority: [u8; 6],
        sub_authority: [u32; 6],
    }
    const TRUSTED_INSTALLER_SID: Sid6 = Sid6 {
        revision: 1,
        sub_authority_count: 6,
        identifier_authority: [0, 0, 0, 0, 0, 5],
        sub_authority: [
            80,
            956_008_885,
            3_418_522_649,
            1_831_038_044,
            1_853_292_631,
            2_271_478_464,
        ],
    };
    let owner_trusted = trusted_sids
        .iter()
        .any(|t| unsafe { EqualSid(owner, t.as_ptr().cast_mut().cast()) } != 0)
        || unsafe {
            EqualSid(
                owner,
                (&TRUSTED_INSTALLER_SID as *const Sid6).cast_mut().cast(),
            )
        } != 0;
    if !owner_trusted {
        return true;
    }
    let mut info = ACL_SIZE_INFORMATION::default();
    if unsafe {
        GetAclInformation(
            dacl.cast(),
            (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    } == 0
    {
        return true;
    }
    let mut denied_masks = vec![0u32; untrusted_sids.len()];
    for idx in 0..info.AceCount {
        let mut ace_ptr: *mut c_void = null_mut();
        if unsafe { GetAce(dacl.cast(), idx, &mut ace_ptr) } == 0 || ace_ptr.is_null() {
            continue;
        }
        let header = unsafe { &*ace_ptr.cast::<ACE_HEADER>() };
        if (header.AceFlags & INHERIT_ONLY_ACE) != 0 {
            continue;
        }
        if header.AceType == 0 {
            let ace = unsafe { &*ace_ptr.cast::<ACCESS_ALLOWED_ACE>() };
            if (ace.Mask & WRITE_MASK) == 0 {
                continue;
            }
            let sid_ptr = (&ace.SidStart as *const u32) as PSID;
            let sid_is_trusted = trusted_sids
                .iter()
                .any(|t| unsafe { EqualSid(sid_ptr, t.as_ptr().cast_mut().cast()) } != 0)
                || unsafe {
                    EqualSid(
                        sid_ptr,
                        (&TRUSTED_INSTALLER_SID as *const Sid6).cast_mut().cast(),
                    )
                } != 0;
            if !sid_is_trusted {
                let matched_denied = untrusted_sids
                    .iter()
                    .enumerate()
                    .find(|(_, u)| unsafe { EqualSid(sid_ptr, u.as_ptr().cast_mut().cast()) } != 0)
                    .map(|(i, _)| denied_masks[i])
                    .unwrap_or(0);
                if (ace.Mask & !matched_denied & WRITE_MASK) != 0 {
                    return true;
                }
            }
        } else if header.AceType == 1 {
            let ace = unsafe { &*ace_ptr.cast::<ACCESS_DENIED_ACE>() };
            let sid_ptr = (&ace.SidStart as *const u32) as PSID;
            if (ace.Mask & READ_EXEC_MASK) != 0
                && trusted_sids
                    .iter()
                    .any(|t| unsafe { EqualSid(sid_ptr, t.as_ptr().cast_mut().cast()) } != 0)
            {
                return true;
            }
            for (i, u) in untrusted_sids.iter().enumerate() {
                if unsafe { EqualSid(sid_ptr, u.as_ptr().cast_mut().cast()) } != 0 {
                    denied_masks[i] |= ace.Mask;
                }
            }
        }
    }
    false
}

fn has_non_reparse_ancestors(path: &Path) -> bool {
    for ancestor in path.ancestors() {
        if ancestor.parent().is_none() {
            break;
        }
        if is_reparse_path(ancestor) {
            return false;
        }
    }
    true
}

fn verify_signed_file(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::Cryptography::{
        CertGetNameStringW, CERT_NAME_SIMPLE_DISPLAY_TYPE,
    };
    use windows_sys::Win32::Security::WinTrust::{
        WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain,
        WTHelperProvDataFromStateData, WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2,
        WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE,
        WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide.as_ptr(),
        hFile: null_mut(),
        pgKnownSubject: null_mut(),
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        pPolicyCallbackData: null_mut(),
        pSIPClientData: null_mut(),
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut file_info,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        hWVTStateData: null_mut(),
        pwszURLReference: null_mut(),
        dwProvFlags: 0,
        dwUIContext: 0,
        pSignatureSettings: null_mut(),
    };
    struct CloseGuard<'a> {
        action: &'a mut windows_sys::core::GUID,
        data: &'a mut WINTRUST_DATA,
    }
    impl Drop for CloseGuard<'_> {
        fn drop(&mut self) {
            if !self.data.hWVTStateData.is_null() {
                self.data.dwStateAction = WTD_STATEACTION_CLOSE;
                unsafe {
                    let _ = WinVerifyTrust(
                        null_mut(),
                        self.action,
                        (self.data as *mut WINTRUST_DATA).cast(),
                    );
                }
                self.data.hWVTStateData = null_mut();
            }
        }
    }
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe { WinVerifyTrust(null_mut(), &mut action, (&mut data as *mut WINTRUST_DATA).cast()) };
    let state_data = data.hWVTStateData;
    let _close = CloseGuard {
        action: &mut action,
        data: &mut data,
    };
    if status != 0 || state_data.is_null() {
        return false;
    }
    let prov_data = unsafe { WTHelperProvDataFromStateData(state_data) };
    if prov_data.is_null() {
        return false;
    }
    let signer = unsafe { WTHelperGetProvSignerFromChain(prov_data, 0, 0, 0) };
    if signer.is_null() {
        return false;
    }
    let leaf_cert = unsafe { WTHelperGetProvCertFromChain(signer, 0) };
    if leaf_cert.is_null() {
        return false;
    }
    let p_cert = unsafe { (*leaf_cert).pCert };
    if p_cert.is_null() {
        return false;
    }
    let mut name_buf = [0u16; 256];
    let chars = unsafe {
        CertGetNameStringW(
            p_cert,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            null(),
            name_buf.as_mut_ptr(),
            name_buf.len() as u32,
        )
    };
    if chars <= 1 {
        return false;
    }
    let subject = String::from_utf16_lossy(&name_buf[..(chars as usize).saturating_sub(1)]);
    subject.contains("SignPath Foundation") || subject.contains("Microsoft")
}

fn is_trusted_vdd_package(inf_path: &Path) -> bool {
    let Some(dir) = inf_path.parent() else {
        return false;
    };
    if !inf_path.is_file() || !dir.is_dir() {
        return false;
    }
    if !has_non_reparse_ancestors(inf_path) {
        return false;
    }
    if path_writable_by_untrusted_principal(dir) || path_writable_by_untrusted_principal(inf_path) {
        return false;
    }
    let cat = dir.join("mttvdd.cat");
    let dll = dir.join("MttVDD.dll");
    cat.is_file()
        && dll.is_file()
        && !is_reparse_path(&cat)
        && !is_reparse_path(&dll)
        && verify_signed_file(&dll)
        && verify_signed_file(&cat)
}

fn find_vdd_inf() -> Option<PathBuf> {
    let repo = env::var("SystemRoot")
        .map(|r| {
            PathBuf::from(r)
                .join("System32")
                .join("DriverStore")
                .join("FileRepository")
        })
        .unwrap_or_else(|_| PathBuf::from(r"C:\Windows\System32\DriverStore\FileRepository"));
    if let Some(driver_store_inf) =
        find_driver_store_vdd_inf_in(&repo, cfg!(target_arch = "aarch64"))
    {
        if is_trusted_vdd_package(&driver_store_inf) {
            return Some(driver_store_inf);
        }
    }

    // Only check the protected install folder's own bundled drivers\display directory.
    if let Ok(exe) = env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            for base in [Some(exe_dir), exe_dir.parent()].into_iter().flatten() {
                let candidate = base.join("drivers").join("display").join("MttVDD.inf");
                if is_trusted_vdd_package(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn reenumerate_root_devnode() {
    unsafe {
        let mut root = 0;
        if CM_Locate_DevNodeW(&mut root, null_mut(), CM_LOCATE_DEVNODE_NORMAL) == CR_SUCCESS {
            let _ = CM_Reenumerate_DevNode(root, CM_REENUMERATE_SYNCHRONOUS);
        }
    }
}

fn rebuild_vdd_from_driver_store(stale_instance_id: &str) -> bool {
    let Some(inf) = find_vdd_inf() else {
        eprintln!(
            "PiuLink owned_vdd_broker: cannot rebuild phantom/unhealthy VDD ({stale_instance_id}): MttVDD.inf not found"
        );
        return false;
    };
    let Some(pnputil) = resolve_pnputil_path() else {
        eprintln!(
            "PiuLink owned_vdd_broker: pnputil.exe not found in System32; cannot rebuild {stale_instance_id}"
        );
        return false;
    };
    let inf_str = inf.to_string_lossy().into_owned();
    eprintln!(
        "PiuLink owned_vdd_broker: attempting 1167/phantom rebuild for {stale_instance_id} using {inf_str}"
    );

    let rm = ProcessCommand::new(&pnputil)
        .args(["/remove-device", stale_instance_id])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    if let Ok(out) = rm {
        if !matches!(out.status.code(), Some(0 | 259 | 1168 | 3010)) {
            eprintln!(
                "PiuLink owned_vdd_broker: pnputil /remove-device {stale_instance_id} returned {:?}",
                out.status.code()
            );
        }
    }

    let inst = ProcessCommand::new(&pnputil)
        .args(["/add-driver", &inf_str, "/install"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match inst {
        Ok(out) if matches!(out.status.code(), Some(0 | 259 | 3010)) => {}
        Ok(out) => {
            eprintln!(
                "PiuLink owned_vdd_broker: pnputil /add-driver failed (exit {:?})",
                out.status.code()
            );
            return false;
        }
        Err(err) => {
            eprintln!("PiuLink owned_vdd_broker: failed to spawn pnputil /add-driver: {err}");
            return false;
        }
    }

    let _ = ProcessCommand::new(&pnputil)
        .args(["/scan-devices"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    reenumerate_root_devnode();
    thread::sleep(Duration::from_millis(500));

    let (dev, new_id, state) = inspect_with_instance();
    if state == DeviceState::Started {
        eprintln!(
            "PiuLink owned_vdd_broker: rebuilt VDD {:?} is Started",
            new_id
        );
        return true;
    }
    if let Some(device) = dev {
        let rc = unsafe { CM_Enable_DevNode(device, 0) };
        if rc == CR_SUCCESS {
            thread::sleep(Duration::from_millis(300));
            let after = inspect().1;
            eprintln!(
                "PiuLink owned_vdd_broker: rebuilt VDD {:?} enabled -> {:?}",
                new_id, after
            );
            return after == DeviceState::Started;
        }
    }
    eprintln!(
        "PiuLink owned_vdd_broker: rebuild finished but VDD state is still {:?}",
        state
    );
    false
}

struct LocalAllocation(*mut c_void);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

pub(crate) fn user_sid(token: &OwnedHandle) -> io::Result<String> {
    let mut bytes = 0;
    unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut bytes) };
    if bytes < size_of::<TOKEN_USER>() as u32 {
        return Err(io::Error::last_os_error());
    }
    let mut storage = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
    win_check(unsafe {
        GetTokenInformation(token.as_raw_handle(), TokenUser, storage.as_mut_ptr().cast(), bytes, &mut bytes)
    })?;
    let user = unsafe { &*storage.as_ptr().cast::<TOKEN_USER>() };
    sid_string(user.User.Sid)
}

pub(crate) fn logon_sid(token: &OwnedHandle) -> io::Result<String> {
    let mut bytes = 0;
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenLogonSid,
            null_mut(),
            0,
            &mut bytes,
        )
    };
    if bytes < size_of::<TOKEN_GROUPS>() as u32 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "missing worker logon SID",
        ));
    }
    // Token information contains pointers and needs native pointer alignment.
    let mut storage = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
    win_check(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenLogonSid,
            storage.as_mut_ptr().cast(),
            bytes,
            &mut bytes,
        )
    })?;
    let groups = unsafe { &*storage.as_ptr().cast::<TOKEN_GROUPS>() };
    if groups.GroupCount != 1 || groups.Groups[0].Sid.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid worker logon SID",
        ));
    }
    sid_string(groups.Groups[0].Sid)
}

fn sid_string(value: *mut c_void) -> io::Result<String> {
    let mut sid = null_mut();
    win_check(unsafe { ConvertSidToStringSidW(value, &mut sid) })?;
    let _allocation = LocalAllocation(sid.cast());
    let length = (0..)
        .find(|&index| unsafe { *sid.add(index) } == 0)
        .unwrap();
    String::from_utf16(unsafe { std::slice::from_raw_parts(sid, length) })
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn event() -> io::Result<OwnedHandle> {
    let raw = unsafe { CreateEventW(null(), 1, 0, null()) };
    if raw.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }
}

pub(crate) struct OwnedDisplayPipe(OwnedHandle);

impl OwnedDisplayPipe {
    pub(crate) fn bind(id: &str, token: &OwnedHandle, explicit_sid: Option<&str>) -> io::Result<Self> {
        let name = wide(&format!(r"\\.\pipe\PiuLinkOwnedDisplay-{id}"));
        let sid = match explicit_sid {
            Some(s) => s.to_string(),
            None => logon_sid(token)?,
        };
        // CreateFileW also needs read-attributes access to open the client
        // handle. Use individual rights so the logon cannot create an
        // additional pipe instance or change the security descriptor.
        let access = FILE_READ_DATA | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE;
        let sddl = wide(&format!("O:SYG:SYD:P(A;;GA;;;SY)(A;;0x{access:08x};;;{sid})"));
        let mut descriptor = null_mut();
        win_check(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        })?;
        let _allocation = LocalAllocation(descriptor);
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let pipe = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                2,
                1,
                IO_TIMEOUT_MS,
                &attributes,
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(pipe) }))
    }

    pub(crate) fn serve(self, process: &OwnedHandle) -> io::Result<OwnedDisplayBroker> {
        let pid = unsafe { GetProcessId(process.as_raw_handle()) };
        if pid == 0 {
            return Err(io::Error::last_os_error());
        }
        let cancel = event()?;
        let server = Server {
            pipe: self.0,
            cancel: cancel.try_clone()?,
            process: process.try_clone()?,
            pid,
            io_event: event()?,
        };
        thread::Builder::new()
            .name("owned-display-broker".into())
            .spawn(move || server.run())?;
        Ok(OwnedDisplayBroker(cancel))
    }
}

pub(crate) struct OwnedDisplayBroker(OwnedHandle);

impl Drop for OwnedDisplayBroker {
    fn drop(&mut self) {
        unsafe { SetEvent(self.0.as_raw_handle()) };
    }
}

struct Server {
    pipe: OwnedHandle,
    cancel: OwnedHandle,
    process: OwnedHandle,
    pid: u32,
    io_event: OwnedHandle,
}

fn is_worker(connected_pid: u32, worker_pid: u32, worker_alive: bool) -> bool {
    worker_alive && worker_pid != 0 && connected_pid == worker_pid
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartupVddAction {
    NoOp,
    ClearStaleLeaseMarker,
    DisableIdle,
    HealAndKeepStarted,
    HealAndDisableIdle,
}

fn needs_startup_recovery(problem: u32) -> bool {
    problem == CM_PROB_FAILED_POST_START
}

fn plan_startup_vdd_action(
    problem: Option<u32>,
    has_phantom: bool,
    has_lease_marker: bool,
    has_idle_disabled_marker: bool,
) -> StartupVddAction {
    match problem {
        Some(CM_PROB_DISABLED) => {
            if has_lease_marker {
                StartupVddAction::ClearStaleLeaseMarker
            } else {
                StartupVddAction::NoOp
            }
        }
        Some(0) => {
            if !has_lease_marker && has_idle_disabled_marker {
                StartupVddAction::DisableIdle
            } else {
                StartupVddAction::NoOp
            }
        }
        Some(p) if needs_startup_recovery(p) => {
            if has_lease_marker {
                StartupVddAction::HealAndKeepStarted
            } else {
                StartupVddAction::HealAndDisableIdle
            }
        }
        Some(_) => StartupVddAction::NoOp,
        None if has_phantom => {
            if has_lease_marker {
                StartupVddAction::HealAndKeepStarted
            } else {
                StartupVddAction::HealAndDisableIdle
            }
        }
        None => StartupVddAction::NoOp,
    }
}

fn is_physical_monitor_instance(instance_id: &str, parent_id: &str) -> bool {
    let inst = instance_id.trim();
    let parent = parent_id.trim();
    if inst.is_empty() || parent.is_empty() {
        return false;
    }
    let inst_upper = inst.to_ascii_uppercase();
    if inst_upper.contains("MTT1337") || inst_upper.starts_with(r"DISPLAY\DEFAULT_MONITOR\") {
        return false;
    }
    let parent_upper = parent.to_ascii_uppercase();
    !parent_upper.starts_with(r"ROOT\")
        && !parent_upper.starts_with(r"SWD\")
        && !parent_upper.starts_with(r"UMB\")
}

fn has_active_physical_monitor() -> bool {
    const MONITOR_CLASS_GUID: &str = "{4d36e96e-e325-11ce-bfc1-08002be10318}";
    let filter = wide(MONITOR_CLASS_GUID);
    let flags = CM_GETIDLIST_FILTER_CLASS | CM_GETIDLIST_FILTER_PRESENT;
    let mut len = 0u32;
    if unsafe { CM_Get_Device_ID_List_SizeW(&mut len, filter.as_ptr(), flags) } != CR_SUCCESS
        || len <= 1
    {
        return false;
    }
    let mut buf = vec![0u16; len as usize];
    if unsafe { CM_Get_Device_ID_ListW(filter.as_ptr(), buf.as_mut_ptr(), len, flags) }
        != CR_SUCCESS
    {
        return false;
    }
    for slice in buf.split(|&ch| ch == 0) {
        if slice.is_empty() {
            break;
        }
        let instance_id = String::from_utf16_lossy(slice);
        let mut dev = 0u32;
        let mut wide_inst = slice.to_vec();
        wide_inst.push(0);
        if unsafe { CM_Locate_DevNodeW(&mut dev, wide_inst.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) }
            != CR_SUCCESS
        {
            continue;
        }
        let mut dev_flags = 0u32;
        let mut problem = 0u32;
        if unsafe { CM_Get_DevNode_Status(&mut dev_flags, &mut problem, dev, 0) } != CR_SUCCESS {
            continue;
        }
        if (dev_flags & DN_STARTED) == 0 || problem != 0 {
            continue;
        }
        let mut parent = 0u32;
        if unsafe { CM_Get_Parent(&mut parent, dev, 0) } != CR_SUCCESS {
            continue;
        }
        let mut parent_buf = [0u16; 260];
        if unsafe {
            CM_Get_Device_IDW(parent, parent_buf.as_mut_ptr(), parent_buf.len() as u32, 0)
        } != CR_SUCCESS
        {
            continue;
        }
        let parent_len = parent_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(parent_buf.len());
        let parent_id = String::from_utf16_lossy(&parent_buf[..parent_len]);
        if is_physical_monitor_instance(&instance_id, &parent_id) {
            return true;
        }
    }
    false
}

fn wait_for_active_physical_monitor(max_attempts: usize, delay: Duration) -> bool {
    for attempt in 0..max_attempts {
        if has_active_physical_monitor() {
            return true;
        }
        if attempt + 1 < max_attempts {
            thread::sleep(delay);
        }
    }
    false
}

fn disable_healed_idle_vdd(lease_marker: &Path, idle_marker: &Path) {
    if let (Some(healed_dev), DeviceState::Started) = inspect() {
        let rc = unsafe { CM_Disable_DevNode(healed_dev, CM_DISABLE_UI_NOT_OK) };
        if rc == CR_SUCCESS {
            write_marker(idle_marker);
        }
    }
    let _ = fs::remove_file(lease_marker);
}

// Device settings are provisioned from the bundled XML by the installer/UI.
// The service must not rewrite shared vendor configuration when it starts.
pub(crate) fn heal_failed_mttvdd_on_startup() {
    let Ok(_operation) = DEVICE_OPERATION.lock() else {
        return;
    };
    let marker = lease_marker_path();
    let idle_marker = idle_disabled_marker_path();
    let has_marker = marker.is_file();
    let has_idle_marker = idle_marker.is_file();
    let (device, instance_id, state) = inspect_with_instance();
    if let Some(device) = device {
        let mut flags = 0;
        let mut problem = 0;
        if unsafe { CM_Get_DevNode_Status(&mut flags, &mut problem, device, 0) } != CR_SUCCESS {
            return;
        }
        match plan_startup_vdd_action(Some(problem), false, has_marker, has_idle_marker) {
            StartupVddAction::NoOp => return,
            StartupVddAction::ClearStaleLeaseMarker => {
                eprintln!(
                    "PiuLink owned_vdd_broker: VDD ({:?}) is already cleanly disabled; removing stale lease marker",
                    instance_id
                );
                let _ = fs::remove_file(&marker);
                return;
            }
            StartupVddAction::DisableIdle => {
                if !wait_for_active_physical_monitor(6, Duration::from_millis(500)) {
                    eprintln!(
                        "PiuLink owned_vdd_broker: VDD ({:?}) restarted after reboot with idle-disabled marker, but no active physical monitor is online yet; keeping VDD enabled for safety",
                        instance_id
                    );
                    return;
                }
                let rc = unsafe { CM_Disable_DevNode(device, CM_DISABLE_UI_NOT_OK) };
                if rc == CR_SUCCESS {
                    eprintln!(
                        "PiuLink owned_vdd_broker: re-disabled idle VDD ({:?}) after reboot (active physical monitor confirmed)",
                        instance_id
                    );
                } else {
                    eprintln!(
                        "PiuLink owned_vdd_broker: failed to re-disable idle VDD ({:?}) after reboot (CR=0x{rc:x})",
                        instance_id
                    );
                }
                return;
            }
            action @ (StartupVddAction::HealAndKeepStarted
            | StartupVddAction::HealAndDisableIdle) => {
                eprintln!(
                    "PiuLink owned_vdd_broker: startup self-check detected unhealthy VDD ({:?}, state={:?}, problem={problem})",
                    instance_id, state
                );
                let mut recovered = false;
                unsafe {
                    if CM_Disable_DevNode(device, CM_DISABLE_UI_NOT_OK) == CR_SUCCESS {
                        thread::sleep(Duration::from_millis(400));
                        if CM_Enable_DevNode(device, 0) == CR_SUCCESS {
                            recovered = true;
                        } else {
                            reenumerate_root_devnode();
                            recovered = CM_Enable_DevNode(device, 0) == CR_SUCCESS;
                        }
                    }
                }
                if !recovered || inspect().1 != DeviceState::Started {
                    if let Some(id) = instance_id.as_deref() {
                        let _ = rebuild_vdd_from_driver_store(id);
                    }
                }
                if action == StartupVddAction::HealAndDisableIdle {
                    disable_healed_idle_vdd(&marker, &idle_marker);
                }
                return;
            }
        }
    }

    // If normal PnP lookup saw Absent, check for a phantom (disconnected) MttVDD
    // node left behind by a prior persisted disable + reboot (error 1167).
    let Some(phantom_id) = locate_phantom_mttvdd() else {
        if state == DeviceState::Absent {
            if has_marker {
                let _ = fs::remove_file(&marker);
            }
            if has_idle_marker {
                let _ = fs::remove_file(&idle_marker);
            }
        }
        return;
    };
    let action = plan_startup_vdd_action(None, true, has_marker, has_idle_marker);
    eprintln!(
        "PiuLink owned_vdd_broker: startup self-check detected phantom VDD ({phantom_id}); attempting automatic recovery"
    );
    reenumerate_root_devnode();
    thread::sleep(Duration::from_millis(300));
    let mut healed = false;
    if let (Some(dev), _, st) = inspect_with_instance() {
        if st == DeviceState::Started {
            healed = true;
        } else if unsafe { CM_Enable_DevNode(dev, 0) } == CR_SUCCESS
            && inspect().1 == DeviceState::Started
        {
            healed = true;
        }
    }
    if !healed {
        let _ = rebuild_vdd_from_driver_store(&phantom_id);
    }
    if action == StartupVddAction::HealAndDisableIdle {
        disable_healed_idle_vdd(&marker, &idle_marker);
    }
}

impl Server {
    fn active(&self) -> bool {
        unsafe {
            WaitForSingleObject(self.cancel.as_raw_handle(), 0) == WAIT_TIMEOUT
                && WaitForSingleObject(self.process.as_raw_handle(), 0) == WAIT_TIMEOUT
        }
    }

    fn peer_is_worker(&self) -> bool {
        let mut pid = 0;
        let result = unsafe { GetNamedPipeClientProcessId(self.pipe.as_raw_handle(), &mut pid) };
        result != 0 && is_worker(pid, self.pid, self.active())
    }

    fn transfer(
        &self,
        timeout: u32,
        operation: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32,
    ) -> io::Result<u32> {
        if !self.active() {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let handle = self.pipe.as_raw_handle();
        let event = self.io_event.as_raw_handle();
        win_check(unsafe { ResetEvent(event) })?;
        let mut overlapped = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        if operation(handle, &mut overlapped) == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
            let handles = [
                self.cancel.as_raw_handle(),
                self.process.as_raw_handle(),
                event,
            ];
            let wait = unsafe {
                WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, timeout)
            };
            if wait != WAIT_OBJECT_0 + 2 {
                let error = match wait {
                    WAIT_TIMEOUT => io::Error::from(io::ErrorKind::TimedOut),
                    WAIT_FAILED => io::Error::last_os_error(),
                    _ => io::Error::from(io::ErrorKind::Interrupted),
                };
                unsafe {
                    // Drop neither OVERLAPPED nor the operation's data buffer until cancellation completes.
                    CancelIoEx(handle, &overlapped);
                    let mut discarded = 0;
                    GetOverlappedResult(handle, &overlapped, &mut discarded, 1);
                }
                return Err(error);
            }
        }
        let mut bytes = 0;
        win_check(unsafe { GetOverlappedResult(handle, &overlapped, &mut bytes, 0) })?;
        Ok(bytes)
    }

    fn command(&self, request: Command) -> [u8; 2] {
        let Ok(_operation) = DEVICE_OPERATION.try_lock() else {
            return BUSY;
        };
        if !self.peer_is_worker() {
            return REFUSED;
        }
        let (device, instance_id, state) = inspect_with_instance();
        let marker = lease_marker_path();
        let idle_marker = idle_disabled_marker_path();
        if request == Command::Status && state == DeviceState::Absent && locate_phantom_mttvdd().is_some() {
            // Report a disconnected phantom MttVDD as Disabled so the worker knows a virtual
            // display is installed and will issue Enable (which runs automatic 1167 recovery).
            return [0, DeviceState::Disabled as u8];
        }
        match request.change_from(state) {
            Ok(None) => {
                if matches!(state, DeviceState::Absent | DeviceState::Disabled) {
                    let _ = fs::remove_file(&marker);
                }
                update_idle_disabled_marker(&idle_marker, request, state);
                return [0, state as u8];
            }
            Ok(Some(enable)) => {
                let Some(device) = device else { return REFUSED };
                if !self.peer_is_worker() {
                    return REFUSED;
                }
                // Use non-persistent disable for on-demand lease teardown so a subsequent
                // reboot never turns ROOT\DISPLAY\* into a disconnected phantom (error 1167).
                let result = unsafe {
                    if enable {
                        CM_Enable_DevNode(device, 0)
                    } else {
                        CM_Disable_DevNode(device, CM_DISABLE_UI_NOT_OK)
                    }
                };
                if result != CR_SUCCESS {
                    if enable {
                        reenumerate_root_devnode();
                        let retry = unsafe { CM_Enable_DevNode(device, 0) };
                        if retry != CR_SUCCESS {
                            let rebuilt = instance_id
                                .as_deref()
                                .is_some_and(rebuild_vdd_from_driver_store);
                            if !rebuilt {
                                let after = inspect().1;
                                return if after == DeviceState::Unhealthy {
                                    [0, DeviceState::Unhealthy as u8]
                                } else {
                                    REFUSED
                                };
                            }
                        }
                    } else {
                        return REFUSED;
                    }
                }
            }
            Err(()) => {
                // On Enable, attempt automatic recovery if the MttVDD node is Unhealthy
                // (e.g. WUDFRd crash) or became a disconnected phantom after reboot.
                if request == Command::Enable {
                    let target_id = instance_id.or_else(locate_phantom_mttvdd);
                    if let Some(id) = target_id {
                        if !self.peer_is_worker() {
                            return REFUSED;
                        }
                        if rebuild_vdd_from_driver_store(&id) {
                            let after = inspect().1;
                            update_lease_marker(&marker, request, DeviceState::Disabled, after);
                            update_idle_disabled_marker(&idle_marker, request, after);
                            return [0, after as u8];
                        }
                        let after = inspect().1;
                        if after == DeviceState::Unhealthy {
                            return [0, DeviceState::Unhealthy as u8];
                        }
                    }
                }
                if state == DeviceState::Unhealthy {
                    return [0, DeviceState::Unhealthy as u8];
                }
                return REFUSED;
            }
        }
        // Accept the PnP result and return current observed state. The worker
        // verifies the final settled state independently.
        let after = inspect().1;
        update_lease_marker(&marker, request, state, after);
        update_idle_disabled_marker(&idle_marker, request, after);
        [0, after as u8]
    }

    fn exchange(&self) {
        if !self.peer_is_worker() {
            return;
        }
        let mut request = [0; 2];
        let transfer = self.transfer(IO_TIMEOUT_MS, |handle, io| unsafe {
            ReadFile(
                handle,
                request.as_mut_ptr(),
                request.len() as u32,
                null_mut(),
                io,
            )
        });
        let response = match transfer {
            Ok(bytes) => Command::parse(&request[..bytes as usize])
                .map_or(REFUSED, |command| self.command(command)),
            Err(error) if error.raw_os_error() == Some(ERROR_MORE_DATA as i32) => REFUSED,
            Err(_) => return,
        };
        let write = self.transfer(IO_TIMEOUT_MS, |handle, io| unsafe {
            WriteFile(
                handle,
                response.as_ptr(),
                response.len() as u32,
                null_mut(),
                io,
            )
        });
        if matches!(write, Ok(2)) {
            // DisconnectNamedPipe discards unread data. Give the client time
            // to read its response and close without using a blocking flush.
            let mut unexpected = 0;
            let _ = self.transfer(IO_TIMEOUT_MS, |handle, io| unsafe {
                ReadFile(handle, &mut unexpected, 1, null_mut(), io)
            });
        }
    }

    fn run(self) {
        while self.active() {
            let result = self.transfer(INFINITE, |handle, io| unsafe {
                ConnectNamedPipe(handle, io)
            });
            match result {
                Ok(_) => {}
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32) => {}
                Err(error) if error.raw_os_error() == Some(ERROR_NO_DATA as i32) => {
                    unsafe { DisconnectNamedPipe(self.pipe.as_raw_handle()) };
                    continue;
                }
                Err(_) => break,
            }
            self.exchange();
            unsafe { DisconnectNamedPipe(self.pipe.as_raw_handle()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_three_one_byte_commands_are_valid() {
        assert_eq!(Command::parse(&[0]), Some(Command::Status));
        assert_eq!(Command::parse(&[1]), Some(Command::Enable));
        assert_eq!(Command::parse(&[2]), Some(Command::Disable));
        assert_eq!(Command::parse(&[3]), None);
        assert_eq!(Command::parse(&[]), None);
        assert_eq!(Command::parse(&[2, 0]), None);
        assert_eq!(Command::parse(b"ROOT\\DISPLAY\\PIULINK"), None);
    }

    #[test]
    fn configured_hardware_id_and_exact_owned_marker_are_required() {
        let ids = wide("ROOT\\EXAMPLE\0root\\mttvdd\0");
        assert!(owns_properties(&ids, &wide(FRIENDLY_NAME)));
        assert!(!owns_properties(
            &wide("ROOT\\Example\0"),
            &wide(FRIENDLY_NAME)
        ));
        assert!(!owns_properties(&ids, &wide("Virtual Display Driver")));
        assert!(!owns_properties(&ids, &wide("piulink virtual display")));
        assert!(!owns_properties(&wide(HARDWARE_ID), &wide(FRIENDLY_NAME)));
        assert!(!owns_properties(
            &wide("ROOT\\MttVDD2\0"),
            &wide(FRIENDLY_NAME)
        ));
    }

    #[test]
    fn allows_only_change_from_a_known_device_state() {
        use Command::*;
        use DeviceState::*;
        assert_eq!(Enable.change_from(Disabled), Ok(Some(true)));
        assert_eq!(Disable.change_from(Started), Ok(Some(false)));
        assert_eq!(Enable.change_from(Started), Ok(None));
        assert_eq!(Disable.change_from(Disabled), Ok(None));
        for state in [Absent, Unhealthy] {
            assert_eq!(Status.change_from(state), Ok(None));
            assert!(Enable.change_from(state).is_err());
            assert!(Disable.change_from(state).is_err());
        }
        assert_eq!(classify_status(DN_STARTED, 0), Started);
        assert_eq!(classify_status(0, CM_PROB_DISABLED), Disabled);
        assert_eq!(classify_status(0, 0), Unhealthy);
        assert_eq!(classify_status(DN_STARTED, CM_PROB_DISABLED), Unhealthy);
    }

    #[test]
    fn only_living_exact_worker_pid_is_authorized() {
        assert!(is_worker(42, 42, true));
        assert!(!is_worker(41, 42, true));
        assert!(!is_worker(42, 42, false));
        assert!(!is_worker(0, 0, true));
    }

    #[test]
    fn only_post_start_failure_triggers_owned_adapter_recovery() {
        assert!(needs_startup_recovery(CM_PROB_FAILED_POST_START));
        assert!(!needs_startup_recovery(0));
        assert!(!needs_startup_recovery(CM_PROB_DISABLED));

        // Disabled MttVDD with a stale lease marker must clear the stale marker, NEVER re-enable VDD.
        assert_eq!(
            plan_startup_vdd_action(Some(CM_PROB_DISABLED), false, true, false),
            StartupVddAction::ClearStaleLeaseMarker
        );
        assert_eq!(
            plan_startup_vdd_action(Some(CM_PROB_DISABLED), false, false, true),
            StartupVddAction::NoOp
        );
        // Healthy started MttVDD after reboot with an idle-disabled marker and no active lease
        // must be re-disabled once a physical monitor is present.
        assert_eq!(
            plan_startup_vdd_action(Some(0), false, false, true),
            StartupVddAction::DisableIdle
        );
        // Healthy started MttVDD with an active lease or user-enabled (no idle marker) stays on.
        assert_eq!(
            plan_startup_vdd_action(Some(0), false, true, true),
            StartupVddAction::NoOp
        );
        assert_eq!(
            plan_startup_vdd_action(Some(0), false, false, false),
            StartupVddAction::NoOp
        );
        // Post-start failure or phantom 1167 without an active lease heals and returns to Disabled.
        assert_eq!(
            plan_startup_vdd_action(Some(CM_PROB_FAILED_POST_START), false, false, false),
            StartupVddAction::HealAndDisableIdle
        );
        assert_eq!(
            plan_startup_vdd_action(None, true, false, false),
            StartupVddAction::HealAndDisableIdle
        );
        assert_eq!(
            plan_startup_vdd_action(Some(CM_PROB_FAILED_POST_START), false, true, false),
            StartupVddAction::HealAndKeepStarted
        );
        assert_eq!(
            plan_startup_vdd_action(None, true, true, false),
            StartupVddAction::HealAndKeepStarted
        );
    }

    #[test]
    fn idle_disabled_marker_persists_on_disable_and_clears_on_enable_or_absent() {
        let dir = env::temp_dir().join(format!("piulink-vdd-idle-marker-{}", std::process::id()));
        let marker = dir.join("owned-vdd-idle-disabled.marker");
        let _ = fs::remove_dir_all(&dir);

        // Disable -> Disabled records idle-disabled intent across reboots.
        update_idle_disabled_marker(&marker, Command::Disable, DeviceState::Disabled);
        assert!(marker.exists());

        // Status while Started (e.g. after reboot) does not clear the marker.
        update_idle_disabled_marker(&marker, Command::Status, DeviceState::Started);
        assert!(marker.exists());

        // Enable -> Started clears idle-disabled intent.
        update_idle_disabled_marker(&marker, Command::Enable, DeviceState::Started);
        assert!(!marker.exists());

        // Re-disable then uninstall (Absent) clears the marker.
        update_idle_disabled_marker(&marker, Command::Disable, DeviceState::Disabled);
        assert!(marker.exists());
        update_idle_disabled_marker(&marker, Command::Status, DeviceState::Absent);
        assert!(!marker.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn classifies_physical_vs_virtual_monitor_instances() {
        assert!(is_physical_monitor_instance(
            r"DISPLAY\HKC2727\7&20DC527C&0&UID2312",
            r"PCI\VEN_1002&DEV_7550&SUBSYS_00421EFE&REV_C0\6&20C83A6&0&00000008"
        ));
        assert!(!is_physical_monitor_instance(
            r"DISPLAY\MTT1337\1&28A6823A&6&UID256",
            r"ROOT\DISPLAY\0000"
        ));
        assert!(!is_physical_monitor_instance(
            r"DISPLAY\DEFAULT_MONITOR\1&8713BCA&0&UID0",
            r"PCI\VEN_1002&DEV_7550\0"
        ));
        assert!(!is_physical_monitor_instance(
            r"DISPLAY\GENERIC\1&1234&0&UID0",
            r"SWD\XvddEnum\XvddRootDevice_Instance"
        ));
    }

    #[test]
    fn lease_marker_persists_on_enable_and_clears_on_disable_or_absent() {
        let dir = env::temp_dir().join(format!("piulink-vdd-marker-{}", std::process::id()));
        let marker = dir.join("owned-vdd-lease.marker");
        let _ = fs::remove_dir_all(&dir);

        // Enable from Disabled -> Started writes durable lease marker.
        update_lease_marker(&marker, Command::Enable, DeviceState::Disabled, DeviceState::Started);
        assert!(marker.exists());

        // Disable removes the marker.
        update_lease_marker(&marker, Command::Disable, DeviceState::Started, DeviceState::Disabled);
        assert!(!marker.exists());

        // Re-enable writes marker, then Absent state clears it.
        update_lease_marker(&marker, Command::Enable, DeviceState::Disabled, DeviceState::Started);
        assert!(marker.exists());
        update_lease_marker(&marker, Command::Status, DeviceState::Started, DeviceState::Absent);
        assert!(!marker.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_matching_arch_mttvdd_inf_in_driver_store() {
        let dir = env::temp_dir().join(format!("piulink-vdd-inf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let amd64_dir = dir.join("mttvdd.inf_amd64_1234567890abcdef");
        let arm64_dir = dir.join("mttvdd.inf_arm64_fedcba0987654321");
        fs::create_dir_all(&amd64_dir).unwrap();
        fs::create_dir_all(&arm64_dir).unwrap();
        fs::write(amd64_dir.join("MttVDD.inf"), b"[Version]\n").unwrap();
        fs::write(arm64_dir.join("MttVDD.inf"), b"[Version]\n").unwrap();

        assert_eq!(
            find_driver_store_vdd_inf_in(&dir, false),
            Some(amd64_dir.join("MttVDD.inf"))
        );
        assert_eq!(
            find_driver_store_vdd_inf_in(&dir, true),
            Some(arm64_dir.join("MttVDD.inf"))
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
