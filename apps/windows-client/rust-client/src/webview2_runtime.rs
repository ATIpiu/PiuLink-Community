use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::Command;
use std::ptr::null_mut;
use std::time::Duration;

use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_TOPMOST,
    MB_YESNO,
};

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

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn download_and_install() -> Result<(), String> {
    let installer = std::env::temp_dir().join(format!(
        "MicrosoftEdgeWebview2Setup-{}.exe",
        std::process::id()
    ));
    let _cleanup = TempFileGuard(installer.clone());
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(90)))
        .build()
        .new_agent();
    let response = agent
        .get(WEBVIEW2_BOOTSTRAPPER_URL)
        .call()
        .map_err(|e| format!("下载失败: {e}"))?;
    let mut reader = response.into_body().into_reader();
    let mut file = File::create(&installer).map_err(|e| format!("创建临时安装包失败: {e}"))?;
    io::copy(&mut reader, &mut file).map_err(|e| format!("写入安装包失败: {e}"))?;
    drop(file);

    let status = Command::new(&installer)
        .args(["/silent", "/install"])
        .status()
        .map_err(|e| format!("启动安装程序失败: {e}"))?;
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
    use super::parse_wide_sz;

    #[test]
    fn parses_registry_pv_wide_string() {
        let wide = [b'1' as u16, b'3' as u16, b'1' as u16, 0, b'x' as u16];
        assert_eq!(parse_wide_sz(&wide, 10).as_deref(), Some("131"));
        assert_eq!(parse_wide_sz(&[0u16; 4], 8).as_deref(), Some(""));
    }
}
