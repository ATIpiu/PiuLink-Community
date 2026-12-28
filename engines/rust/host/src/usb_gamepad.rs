use crate::gamepad::Feedback;
use crate::gamepad_report::{Event, State};
use anyhow::{anyhow, Result};
use std::{ffi::c_void, os::windows::ffi::OsStrExt, path::Path, ptr::NonNull, sync::OnceLock};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, LocalFree, ERROR_SUCCESS, HLOCAL},
    Security::{
        Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT},
        CreateWellKnownSid, EqualSid, GetAce, GetAclInformation, WinAuthenticatedUserSid,
        WinBuiltinAdministratorsSid, WinBuiltinUsersSid, WinLocalSystemSid, WinWorldSid,
        ACCESS_ALLOWED_ACE, ACCESS_DENIED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION,
        AclSizeInformation, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, PSID,
    },
    Storage::FileSystem::{
        GetFileAttributesW, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
    },
    System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
        LOAD_LIBRARY_SEARCH_SYSTEM32,
    },
};

const EXPECTED_PIULINK_USB_ABI_VERSION: u32 = 1;

struct Extended {
    touch: unsafe extern "C" fn(*mut c_void, u8, u32, f32, f32) -> i32,
    motion: unsafe extern "C" fn(*mut c_void, u8, f32, f32, f32) -> i32,
    battery: unsafe extern "C" fn(*mut c_void, u8, u8) -> i32,
    triggers: unsafe extern "C" fn(*mut c_void, *mut u8) -> i32,
}

struct Api {
    extended: Option<Extended>,
    probe: unsafe extern "C" fn() -> u32,
    open: unsafe extern "C" fn(u32, u32) -> *mut c_void,
    alive: unsafe extern "C" fn(*mut c_void) -> i32,
    update: unsafe extern "C" fn(*mut c_void, u32, u8, u8, i16, i16, i16, i16) -> i32,
    feedback: unsafe extern "C" fn(*mut c_void, *mut u8) -> i32,
    close: unsafe extern "C" fn(*mut c_void),
}

fn is_reparse_path(path: &Path) -> bool {
    let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let attrs = unsafe { GetFileAttributesW(w.as_ptr()) };
    attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0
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

fn path_writable_by_untrusted_principal(path: &Path) -> bool {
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
    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let status = unsafe {
        GetNamedSecurityInfoW(
            w.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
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
        // NULL DACL grants Everyone full access.
        return true;
    }

    let make_well_known_sid = |well_known| -> Option<Vec<u8>> {
        let mut size = 68u32;
        let mut buf = vec![0u8; size as usize];
        if unsafe {
            CreateWellKnownSid(well_known, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
        } != 0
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
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    } == 0
    {
        return true;
    }
    let mut denied_masks = vec![0u32; untrusted_sids.len()];
    for idx in 0..info.AceCount {
        let mut ace_ptr: *mut c_void = std::ptr::null_mut();
        if unsafe { GetAce(dacl.cast(), idx, &mut ace_ptr) } == 0 || ace_ptr.is_null() {
            continue;
        }
        let header = unsafe { &*ace_ptr.cast::<ACE_HEADER>() };
        if (header.AceFlags & INHERIT_ONLY_ACE) != 0 {
            continue;
        }
        // ACCESS_ALLOWED_ACE_TYPE == 0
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

fn verify_usb_dll_authenticode(dll: &Path) -> bool {
    use std::ptr::null_mut;
    use windows_sys::Win32::Security::Cryptography::{
        CertGetNameStringW, CERT_NAME_SIMPLE_DISPLAY_TYPE,
    };
    use windows_sys::Win32::Security::WinTrust::{
        WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain,
        WTHelperProvDataFromStateData, WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2,
        WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE,
        WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };

    let wide_path: Vec<u16> = dll.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide_path.as_ptr(),
        hFile: null_mut(),
        pgKnownSubject: null_mut(),
    };
    let mut trust_data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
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
    struct TrustCloseGuard<'a> {
        action: &'a mut windows_sys::core::GUID,
        data: &'a mut WINTRUST_DATA,
    }
    impl Drop for TrustCloseGuard<'_> {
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
    let status = unsafe {
        WinVerifyTrust(
            null_mut(),
            &mut action,
            (&mut trust_data as *mut WINTRUST_DATA).cast(),
        )
    };
    let state_data = trust_data.hWVTStateData;
    let _close = TrustCloseGuard {
        action: &mut action,
        data: &mut trust_data,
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
            std::ptr::null(),
            name_buf.as_mut_ptr(),
            name_buf.len() as u32,
        )
    };
    if chars <= 1 {
        return false;
    }
    let subject = String::from_utf16_lossy(&name_buf[..(chars as usize).saturating_sub(1)]);
    subject.contains("ATIPiu") || subject.contains("PiuLink") || subject.contains("SignPath") || subject.contains("Microsoft")
}

fn is_trusted_usb_dll(dll: &Path) -> bool {
    let Some(parent) = dll.parent() else {
        return false;
    };
    if !dll.is_file() || !parent.is_dir() {
        return false;
    }
    if !has_non_reparse_ancestors(dll) {
        eprintln!(
            "USB gamepad: rejecting {} because path contains a reparse point or symlink",
            dll.display()
        );
        return false;
    }
    if path_writable_by_untrusted_principal(parent) || path_writable_by_untrusted_principal(dll) {
        eprintln!(
            "USB gamepad: rejecting {} because file or parent directory is writable by untrusted users",
            dll.display()
        );
        return false;
    }
    #[cfg(all(not(debug_assertions), not(test)))]
    {
        let exe_signed = std::env::current_exe()
            .ok()
            .is_some_and(|exe| verify_usb_dll_authenticode(&exe));
        if !verify_usb_dll_authenticode(dll) {
            if exe_signed {
                eprintln!(
                    "USB gamepad: rejecting {} because Authenticode signature is missing or untrusted (host executable is signed)",
                    dll.display()
                );
                return false;
            }
            eprintln!(
                "USB gamepad: warning: {} lacks a trusted Authenticode signature; allowing load based on protected install-dir ACL",
                dll.display()
            );
        }
    }
    #[cfg(any(debug_assertions, test))]
    let _ = verify_usb_dll_authenticode;
    true
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let dll = std::env::current_exe()
            .ok()?
            .with_file_name("piulink_usb_devices.dll");
        if !is_trusted_usb_dll(&dll) {
            return None;
        }
        let path: Vec<_> = dll.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            let module = LoadLibraryExW(
                path.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if module.is_null() {
                return None;
            }
            macro_rules! symbol {
                ($name:literal) => {
                    std::mem::transmute(GetProcAddress(module, concat!($name, "\0").as_ptr())?)
                };
            }
            let loaded = (|| {
                let abi_version: unsafe extern "C" fn() -> u32 =
                    symbol!("piulink_usb_abi_version");
                if abi_version() != EXPECTED_PIULINK_USB_ABI_VERSION {
                    return None;
                }
                Some(Api {
                    extended: (|| {
                        Some(Extended {
                            touch: symbol!("piulink_usb_pad_touch"),
                            motion: symbol!("piulink_usb_pad_motion"),
                            battery: symbol!("piulink_usb_pad_battery"),
                            triggers: symbol!("piulink_usb_pad_triggers"),
                        })
                    })(),
                    probe: symbol!("piulink_usb_probe"),
                    open: symbol!("piulink_usb_open"),
                    alive: symbol!("piulink_usb_alive"),
                    update: symbol!("piulink_usb_pad"),
                    feedback: symbol!("piulink_usb_feedback"),
                    close: symbol!("piulink_usb_close"),
                })
            })();
            if loaded.is_none() {
                FreeLibrary(module);
            }
            // Successful modules live as long as their function pointers.
            loaded
        }
    })
    .as_ref()
}

pub fn available() -> bool {
    api().is_some_and(|api| (unsafe { (api.probe)() } & 2) != 0)
}

pub fn supports_extended_input() -> bool {
    api().is_some_and(|api| api.extended.is_some() && (unsafe { (api.probe)() } & 2) != 0)
}

thread_local! {
    /// Per-thread monotonic session owner ID used when `DualSense::open(slot)` is called
    /// from a per-session gamepad worker thread without an explicit `session_id`.
    static THREAD_GAMEPAD_SESSION_ID: u64 = crate::input_arbiter::next_session_id();
}

pub struct DualSense {
    api: &'static Api,
    handle: NonNull<c_void>,
    pool_claim: Option<(u64, usize)>,
}

impl DualSense {
    pub fn open(slot: usize) -> Result<Self> {
        let session_id = THREAD_GAMEPAD_SESSION_ID.with(|id| *id);
        Self::open_for_session(session_id, slot)
    }

    pub fn open_for_session(session_id: u64, client_slot: usize) -> Result<Self> {
        let pool = crate::input_arbiter::global_gamepad_pool();
        let host_slot = pool.acquire(session_id, client_slot).ok_or_else(|| {
            anyhow!(
                "All {} USB/IP DualSense gamepad slots are in use",
                crate::input_arbiter::GlobalGamepadPool::MAX_PADS
            )
        })?;
        let api = match api() {
            Some(api) => api,
            None => {
                pool.release(session_id, client_slot);
                return Err(anyhow!("USB/IP gamepad helper unavailable"));
            }
        };
        let handle = match NonNull::new(unsafe { (api.open)(2, host_slot as u32) }) {
            Some(handle) => handle,
            None => {
                pool.release(session_id, client_slot);
                return Err(anyhow!("Could not attach the USB/IP DualSense"));
            }
        };
        Ok(Self {
            api,
            handle,
            pool_claim: Some((session_id, client_slot)),
        })
    }
    pub fn alive(&self) -> bool {
        unsafe { (self.api.alive)(self.handle.as_ptr()) == 1 }
    }
    pub fn update(&self, state: State) -> bool {
        let [lx, ly, rx, ry] = state.sticks;
        let [lt, rt] = state.triggers;
        unsafe {
            (self.api.update)(self.handle.as_ptr(), state.buttons, lt, rt, lx, ly, rx, ry) == 1
        }
    }
    pub fn extended(&self) -> bool {
        self.api.extended.is_some()
    }

    pub fn send_event(&self, event: Event, capabilities: u16) -> bool {
        let Some(api) = &self.api.extended else {
            return true;
        };
        let raw = self.handle.as_ptr();
        unsafe {
            match event {
                Event::Touch {
                    kind,
                    id,
                    xy: [x, y],
                } if capabilities & 8 != 0 => (api.touch)(raw, kind, id, x, y) == 1,
                Event::Motion {
                    kind,
                    axes: [x, y, z],
                } if (kind == 1 && capabilities & 0x10 != 0)
                    || (kind == 2 && capabilities & 0x20 != 0) =>
                {
                    (api.motion)(raw, kind, x, y, z) == 1
                }
                Event::Battery { kind, percentage } if capabilities & 0x40 != 0 => {
                    (api.battery)(raw, kind, percentage) == 1
                }
                _ => true,
            }
        }
    }

    pub fn adaptive_triggers(&self, index: u16) -> Option<Feedback> {
        let api = self.api.extended.as_ref()?;
        let mut raw = [0u8; 23];
        if unsafe { (api.triggers)(self.handle.as_ptr(), raw.as_mut_ptr()) } != 1
            || raw[0] & 0x0c == 0
        {
            return None;
        }
        let [flags, type_left, l0, l1, l2, l3, l4, l5, l6, l7, l8, l9, type_right, r0, r1, r2, r3, r4, r5, r6, r7, r8, r9] =
            raw;
        Some(Feedback::AdaptiveTriggers {
            index,
            event_flags: flags & 0x0c,
            type_left,
            left: [l0, l1, l2, l3, l4, l5, l6, l7, l8, l9],
            type_right,
            right: [r0, r1, r2, r3, r4, r5, r6, r7, r8, r9],
        })
    }

    pub fn feedback(&self) -> Option<([u8; 2], Option<[u8; 3]>)> {
        let mut data = [0; 5];
        if unsafe { (self.api.feedback)(self.handle.as_ptr(), data.as_mut_ptr()) } == 1 {
            let [weak, strong, red, green, blue] = data;
            Some(([strong, weak], Some([red, green, blue])))
        } else {
            None
        }
    }
}
impl Drop for DualSense {
    fn drop(&mut self) {
        unsafe {
            (self.api.close)(self.handle.as_ptr());
        }
        if let Some((session_id, client_slot)) = self.pool_claim.take() {
            crate::input_arbiter::global_gamepad_pool().release(session_id, client_slot);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[derive(Default)]
    struct Fixture {
        last: Option<State>,
        closed: bool,
        feedback_pending: bool,
        trigger_pending: bool,
        touched: Option<(u8, u32, f32, f32)>,
        moved: Option<(u8, f32, f32, f32)>,
        charge: Option<(u8, u8)>,
    }

    unsafe extern "C" fn probe() -> u32 {
        2
    }
    unsafe extern "C" fn open(_: u32, _: u32) -> *mut c_void {
        std::ptr::null_mut()
    }
    unsafe extern "C" fn alive(_: *mut c_void) -> i32 {
        1
    }
    unsafe extern "C" fn update(
        handle: *mut c_void,
        buttons: u32,
        lt: u8,
        rt: u8,
        lx: i16,
        ly: i16,
        rx: i16,
        ry: i16,
    ) -> i32 {
        (*handle.cast::<Fixture>()).last = Some(State {
            buttons,
            triggers: [lt, rt],
            sticks: [lx, ly, rx, ry],
        });
        1
    }
    unsafe extern "C" fn feedback(handle: *mut c_void, output: *mut u8) -> i32 {
        if !std::mem::take(&mut (*handle.cast::<Fixture>()).feedback_pending) {
            return 0;
        }
        output.copy_from_nonoverlapping([11_u8, 22, 33, 44, 55].as_ptr(), 5);
        1
    }
    unsafe extern "C" fn close(handle: *mut c_void) {
        (*handle.cast::<Fixture>()).closed = true;
    }
    unsafe extern "C" fn touch(p: *mut c_void, kind: u8, id: u32, x: f32, y: f32) -> i32 {
        (*p.cast::<Fixture>()).touched = Some((kind, id, x, y));
        1
    }
    unsafe extern "C" fn motion(p: *mut c_void, kind: u8, x: f32, y: f32, z: f32) -> i32 {
        (*p.cast::<Fixture>()).moved = Some((kind, x, y, z));
        1
    }
    unsafe extern "C" fn battery(p: *mut c_void, kind: u8, percentage: u8) -> i32 {
        (*p.cast::<Fixture>()).charge = Some((kind, percentage));
        1
    }
    unsafe extern "C" fn triggers(p: *mut c_void, out: *mut u8) -> i32 {
        if !std::mem::take(&mut (*p.cast::<Fixture>()).trigger_pending) {
            return 0;
        }
        let mut raw = [0u8; 23];
        raw[0] = 12;
        for (index, b) in raw[1..].iter_mut().enumerate() {
            *b = 0xa0 + index as u8;
        }
        out.copy_from_nonoverlapping(raw.as_ptr(), raw.len());
        1
    }

    pub(crate) fn extended_roundtrip(run: impl FnOnce(DualSense), enabled: bool) {
        static EXTENDED_API: Api = Api {
            extended: Some(Extended {
                touch,
                motion,
                battery,
                triggers,
            }),
            probe,
            open,
            alive,
            update,
            feedback,
            close,
        };
        let mut fixture = Fixture {
            trigger_pending: true,
            feedback_pending: true,
            ..Default::default()
        };
        run(DualSense {
            api: &EXTENDED_API,
            handle: NonNull::from(&mut fixture).cast(),
            pool_claim: None,
        });
        assert_eq!(fixture.touched, enabled.then_some((1, 19, 0.25, 0.75)));
        assert_eq!(fixture.moved, enabled.then_some((2, 3., 4., 5.)));
        assert_eq!(fixture.charge, enabled.then_some((3, 72)));
        assert!(fixture.closed);
    }

    static API: Api = Api {
        extended: None,
        probe,
        open,
        alive,
        update,
        feedback,
        close,
    };

    #[test]
    fn native_report_feedback_and_detach_preserve_control_values() {
        let mut fixture = Fixture {
            feedback_pending: true,
            ..Default::default()
        };
        let target = DualSense {
            api: &API,
            handle: NonNull::from(&mut fixture).cast(),
            pool_claim: None,
        };
        let state = State {
            buttons: 0x12000,
            triggers: [7, 81],
            sticks: [i16::MIN, 123, -456, i16::MAX],
        };
        assert!(target.alive());
        assert!(target.update(state));
        assert_eq!(target.feedback(), Some(([22, 11], Some([33, 44, 55]))));
        assert_eq!(target.feedback(), None);
        drop(target);
        assert_eq!(fixture.last, Some(state));
        assert!(fixture.closed);
    }

    #[test]
    fn trusted_usb_dll_checks_ancestors_and_missing_paths() {
        let dir = std::env::temp_dir().join(format!("piulink-usb-pad-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let fake_dll = dir.join("piulink_usb_devices.dll");
        let _ = std::fs::remove_file(&fake_dll);
        assert!(!super::is_trusted_usb_dll(&fake_dll));
        std::fs::write(&fake_dll, b"MZfake").unwrap();
        assert!(!super::is_trusted_usb_dll(&fake_dll));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dualsense_drop_releases_global_gamepad_pool_claim() {
        let pool = crate::input_arbiter::global_gamepad_pool();
        let session_a = crate::input_arbiter::next_session_id();
        let session_b = crate::input_arbiter::next_session_id();
        let slot_a = pool.acquire(session_a, 0).expect("slot a");
        let slot_b = pool.acquire(session_b, 0).expect("slot b");
        assert_ne!(slot_a, slot_b);

        let mut fixture = Fixture::default();
        let pad_a = DualSense {
            api: &API,
            handle: NonNull::from(&mut fixture).cast(),
            pool_claim: Some((session_a, 0)),
        };
        drop(pad_a);
        assert!(fixture.closed);
        assert_eq!(pool.slot_of(session_a, 0), None);
        assert_eq!(pool.slot_of(session_b, 0), Some(slot_b));
        pool.release(session_b, 0);
    }
}
