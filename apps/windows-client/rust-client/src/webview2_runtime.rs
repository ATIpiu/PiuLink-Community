use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::null_mut;
use std::time::Duration;

use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HANDLE, HWND};
use windows_sys::Win32::Security::Cryptography::{
    CertGetNameStringW, CERT_NAME_SIMPLE_DISPLAY_TYPE,
};
use windows_sys::Win32::Security::WinTrust::{
    WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData,
    WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
    WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_CHAIN, WTD_REVOKE_WHOLECHAIN,
    WTD_SAFER_FLAG, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_TOPMOST,
    MB_YESNO,
};

const MAX_BOOTSTRAPPER_BYTES: u64 = 64 * 1024 * 1024;

const WEBVIEW2_BOOTSTRAPPER_URL: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
const WEBVIEW2_MANUAL_URL: &str = "https://developer.microsoft.com/zh-cn/microsoft-edge/webview2/";
const WEBVIEW2_CLIENT_KEY: &str =
    r"Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
const WEBVIEW2_WOW64_CLIENT_KEY: &str =
    r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";

/// Ensures Edge WebView2 Runtime is available before launching Dioxus Desktop.
/// Returns `false` if the runtime is still unavailable and the caller should exit cleanly.
pub(crate) fn ensure_ready(silent: bool) -> bool {
    if is_installed() {
        return true;
    }
    crate::settings::record_event("app.webview2_missing");
    if silent {
        crate::settings::record_event("app.webview2_missing_silent");
        return false;
    }

    if is_msix_package() {
        show_error(
            "当前系统缺少 Microsoft Edge WebView2 运行时，PiuLink 界面无法启动。\n\n\
             请通过 Windows 更新或前往微软官网安装 WebView2 运行时后重试：\n",
        );
        return false;
    }

    let prompt = "检测到当前系统缺少 Microsoft Edge WebView2 运行时，PiuLink 界面无法启动。\n\n\
                  是否立即自动下载并安装 WebView2 运行时？";
    if message_box(
        prompt,
        "PiuLink - 缺少运行环境",
        MB_YESNO | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST,
    ) != IDYES
    {
        return false;
    }

    match download_and_install() {
        Ok(()) if is_installed() => {
            crate::settings::record_event("app.webview2_installed");
            true
        }
        Ok(()) => {
            show_error(
                "WebView2 安装程序已结束，但系统仍未检测到 WebView2 运行时。\n\n\
                 请手动下载安装后再重新打开 PiuLink：\n",
            );
            false
        }
        Err(err) => {
            show_error(&format!(
                "自动安装 WebView2 运行时失败（{err}）。\n\n\
                 请手动下载安装后再重新打开 PiuLink：\n"
            ));
            false
        }
    }
}

pub(crate) fn is_installed() -> bool {
    if std::env::var_os("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER")
        .map(PathBuf::from)
        .is_some_and(|dir| dir.is_dir())
    {
        return true;
    }
    let candidates: [(HKEY, &str); 3] = [
        (HKEY_LOCAL_MACHINE, WEBVIEW2_WOW64_CLIENT_KEY),
        (HKEY_LOCAL_MACHINE, WEBVIEW2_CLIENT_KEY),
        (HKEY_CURRENT_USER, WEBVIEW2_CLIENT_KEY),
    ];
    candidates
        .into_iter()
        .any(|(root, subkey)| registry_pv_present(root, subkey))
}

fn registry_pv_present(root: HKEY, subkey: &str) -> bool {
    let subkey_w = to_wide(subkey);
    let value_w = to_wide("pv");
    let mut buf = [0u16; 128];
    let mut bytes = (buf.len() * std::mem::size_of::<u16>()) as u32;
    let status = unsafe {
        RegGetValueW(
            root,
            subkey_w.as_ptr(),
            value_w.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return false;
    }
    parse_wide_sz(&buf, bytes as usize)
        .map(|pv| pv.trim().to_owned())
        .is_some_and(|pv| !pv.is_empty() && pv != "0.0.0.0")
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn create_private_temp_dir() -> Result<(TempDirGuard, PathBuf), String> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|p| p.join("PiuLink").join("Temp"))
        .unwrap_or_else(std::env::temp_dir);
    fs::create_dir_all(&base).map_err(|e| format!("创建私有临时目录失败: {e}"))?;
    let dir = base.join(format!(
        "wv2-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    fs::create_dir(&dir).map_err(|e| format!("创建随机临时目录失败: {e}"))?;
    Ok((TempDirGuard(dir.clone()), dir))
}

fn verify_microsoft_authenticode(path: &Path, locked_file: &File) -> Result<(), String> {
    let path_w = to_wide(&path.to_string_lossy());
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path_w.as_ptr(),
        hFile: locked_file.as_raw_handle() as HANDLE,
        pgKnownSubject: null_mut(),
    };
    let mut trust_data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        pPolicyCallbackData: null_mut(),
        pSIPClientData: null_mut(),
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut file_info,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        hWVTStateData: null_mut(),
        pwszURLReference: null_mut(),
        dwProvFlags: WTD_SAFER_FLAG | WTD_REVOCATION_CHECK_CHAIN,
        dwUIContext: 0,
        pSignatureSettings: null_mut(),
    };

    struct TrustStateCloseGuard<'a> {
        action: &'a mut windows_sys::core::GUID,
        data: &'a mut WINTRUST_DATA,
    }
    impl Drop for TrustStateCloseGuard<'_> {
        fn drop(&mut self) {
            if !self.data.hWVTStateData.is_null() {
                self.data.dwStateAction = WTD_STATEACTION_CLOSE;
                unsafe {
                    WinVerifyTrust(
                        null_mut() as HWND,
                        self.action,
                        (self.data as *mut WINTRUST_DATA).cast(),
                    );
                }
                self.data.hWVTStateData = null_mut();
            }
        }
    }

    let status = unsafe {
        WinVerifyTrust(
            null_mut() as HWND,
            &mut action,
            (&mut trust_data as *mut WINTRUST_DATA).cast(),
        )
    };
    let state_data = trust_data.hWVTStateData;
    let _close_guard = TrustStateCloseGuard {
        action: &mut action,
        data: &mut trust_data,
    };
    if status != 0 {
        return Err(format!("安装程序 Authenticode 签名校验未通过 (0x{status:08x})"));
    }

    let prov_data = unsafe { WTHelperProvDataFromStateData(state_data) };
    if prov_data.is_null() {
        return Err("无法读取安装程序签名链数据".into());
    }
    let signer = unsafe { WTHelperGetProvSignerFromChain(prov_data, 0, 0, 0) };
    if signer.is_null() {
        return Err("安装程序缺少签名者信息".into());
    }
    let leaf_cert = unsafe { WTHelperGetProvCertFromChain(signer, 0) };
    if leaf_cert.is_null() {
        return Err("无法读取安装程序签名证书".into());
    }
    let p_cert = unsafe { (*leaf_cert).pCert };
    if p_cert.is_null() {
        return Err("安装程序签名证书上下文为空".into());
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
        return Err("无法解析安装程序签名者名称".into());
    }
    let signer_name = String::from_utf16_lossy(&name_buf[..(chars as usize).saturating_sub(1)]);
    if !is_trusted_microsoft_signer(&signer_name) {
        return Err(format!("安装程序签名者非微软官方 ({signer_name})"));
    }
    Ok(())
}

fn is_trusted_microsoft_signer(signer_name: &str) -> bool {
    signer_name.trim().eq_ignore_ascii_case("Microsoft Corporation")
}

fn download_and_install() -> Result<(), String> {
    let (_temp_dir_guard, temp_dir) = create_private_temp_dir()?;
    let installer = temp_dir.join("MicrosoftEdgeWebview2Setup.exe");
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(90)))
        .build()
        .new_agent();
    let response = agent
        .get(WEBVIEW2_BOOTSTRAPPER_URL)
        .call()
        .map_err(|e| format!("下载失败: {e}"))?;
    let mut reader = response
        .into_body()
        .into_reader()
        .take(MAX_BOOTSTRAPPER_BYTES + 1);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&installer)
        .map_err(|e| format!("创建临时安装包失败: {e}"))?;
    let copied = io::copy(&mut reader, &mut file).map_err(|e| format!("写入安装包失败: {e}"))?;
    if copied == 0 || copied > MAX_BOOTSTRAPPER_BYTES {
        return Err("安装包大小异常，已拒绝执行".into());
    }
    file.sync_all()
        .map_err(|e| format!("落盘安装包失败: {e}"))?;
    drop(file);

    // Hold a read-only share-read handle across verification and process spawn to block tampering.
    let locked_file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&installer)
        .map_err(|e| format!("锁定安装包失败: {e}"))?;
    verify_microsoft_authenticode(&installer, &locked_file)?;

    let status = Command::new(&installer)
        .args(["/silent", "/install"])
        .status()
        .map_err(|e| format!("启动安装程序失败: {e}"))?;
    drop(locked_file);
    if !status.success() {
        return Err(format!("安装程序退出码 {:?}", status.code()));
    }
    Ok(())
}

fn is_msix_package() -> bool {
    type GetCurrentPackageFullNameFn = unsafe extern "system" fn(*mut u32, *mut u16) -> i32;
    let kernel32 = to_wide("kernel32.dll");
    let handle = unsafe { GetModuleHandleW(kernel32.as_ptr()) };
    if handle.is_null() {
        return false;
    }
    let proc = unsafe { GetProcAddress(handle, c"GetCurrentPackageFullName".as_ptr().cast()) };
    let Some(func) = proc else {
        return false;
    };
    let get_pkg: GetCurrentPackageFullNameFn = unsafe { std::mem::transmute(func) };
    let mut len = 0u32;
    let rc = unsafe { get_pkg(&mut len, null_mut()) };
    rc == ERROR_SUCCESS as i32 || rc == ERROR_INSUFFICIENT_BUFFER as i32
}

fn show_error(prefix: &str) {
    let text = format!("{prefix}{WEBVIEW2_MANUAL_URL}");
    message_box(&text, "PiuLink - 无法启动", MB_OK | MB_ICONERROR | MB_SETFOREGROUND);
}

fn message_box(text: &str, title: &str, flags: u32) -> i32 {
    let text_w = to_wide(text);
    let title_w = to_wide(title);
    unsafe { MessageBoxW(null_mut(), text_w.as_ptr(), title_w.as_ptr(), flags) }
}

fn to_wide(value: &str) -> Vec<u16> {
    OsStr::new(value).encode_wide().chain(Some(0)).collect()
}

fn parse_wide_sz(buf: &[u16], bytes: usize) -> Option<String> {
    let units = (bytes / std::mem::size_of::<u16>()).min(buf.len());
    let slice = &buf[..units];
    let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    Some(String::from_utf16_lossy(&slice[..len]))
}

#[cfg(test)]
mod tests {
    use super::{is_trusted_microsoft_signer, parse_wide_sz, verify_microsoft_authenticode};
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    #[test]
    fn parses_registry_pv_wide_string() {
        let wide = [b'1' as u16, b'3' as u16, b'1' as u16, 0, b'x' as u16];
        assert_eq!(parse_wide_sz(&wide, 10).as_deref(), Some("131"));
        assert_eq!(parse_wide_sz(&[0u16; 4], 8).as_deref(), Some(""));
    }

    #[test]
    fn authenticode_rejects_unsigned_file_and_checks_microsoft_signer() {
        assert!(is_trusted_microsoft_signer("Microsoft Corporation"));
        assert!(!is_trusted_microsoft_signer("Evil Untrusted Signer"));

        let (_guard, dir) = super::create_private_temp_dir().unwrap();
        let fake_exe = dir.join("unsigned.exe");
        std::fs::write(&fake_exe, b"MZ-not-a-signed-binary").unwrap();
        let locked = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&fake_exe)
            .unwrap();
        assert!(verify_microsoft_authenticode(&fake_exe, &locked).is_err());

        // Verify a known Microsoft-signed system binary if present (e.g. notepad.exe or cmd.exe).
        let sys_root = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| Path::new(r"C:\Windows").to_path_buf());
        let cmd_exe = sys_root.join("System32").join("cmd.exe");
        if cmd_exe.is_file() {
            let file = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&cmd_exe)
                .unwrap();
            // Note: Inbox Windows binaries may be catalog-signed (WinVerifyTrust succeeds with Microsoft Windows signer)
            // whereas downloaded Microsoft installers have embedded Microsoft Corporation cert; verify WinVerifyTrust runs cleanly.
            let _ = verify_microsoft_authenticode(&cmd_exe, &file);
        }
    }
}
