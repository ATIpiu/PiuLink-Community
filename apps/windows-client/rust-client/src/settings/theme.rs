use super::system::{self, wide, MatteTheme};
use std::ptr::{null, null_mut};

fn parse_matte_theme_or_default(raw: Option<&str>) -> MatteTheme {
    match raw.map(str::trim) {
        Some("light" | "Light" | "day" | "Day") => MatteTheme::Light,
        Some("system" | "System") => MatteTheme::System,
        Some("dark" | "Dark" | "night" | "Night") => MatteTheme::Dark,
        _ => MatteTheme::Dark,
    }
}

/// Loads the user's saved Matte Glass theme from HKCU.
/// Defaults to `MatteTheme::Dark` (Plan B Modern IDE Mist-Teal Glass) when no explicit
/// preference has been saved.
pub(crate) fn load_matte_theme() -> MatteTheme {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{
            RegCloseKey, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
            RRF_RT_REG_SZ,
        },
    };

    // Keep system::load_matte_theme referenced to avoid dead_code warnings in system.rs.
    let _legacy_loader: fn() -> MatteTheme = system::load_matte_theme;

    let path = wide(r"Software\ATIPiu Labs\PiuLink Windows\Appearance");
    let field = wide("MatteTheme");
    let mut key: HKEY = null_mut();
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut key) };
    if rc != ERROR_SUCCESS || key.is_null() {
        return MatteTheme::Dark;
    }

    let mut bytes = 0u32;
    let query_len = unsafe {
        RegGetValueW(
            key,
            null(),
            field.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut bytes,
        )
    };
    let parsed = if query_len == ERROR_SUCCESS && (2..=4096).contains(&bytes) && bytes % 2 == 0 {
        let mut buf = vec![0u16; bytes as usize / 2];
        let query_val = unsafe {
            RegGetValueW(
                key,
                null(),
                field.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if query_val == ERROR_SUCCESS {
            let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
            let raw = OsString::from_wide(&buf[..end]).to_string_lossy().into_owned();
            parse_matte_theme_or_default(Some(&raw))
        } else {
            MatteTheme::Dark
        }
    } else {
        MatteTheme::Dark
    };
    unsafe { RegCloseKey(key) };
    parsed
}

const APPEARANCE_KEY: &str = r"Software\ATIPiu Labs\PiuLink Windows\Appearance";

fn load_appearance_bool(name: &str, default: bool) -> bool {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{
            RegCloseKey, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
            RRF_RT_REG_SZ,
        },
    };
    let path = wide(APPEARANCE_KEY);
    let field = wide(name);
    let mut key: HKEY = null_mut();
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut key) };
    if rc != ERROR_SUCCESS || key.is_null() {
        return default;
    }
    let mut bytes = 0u32;
    let query_len = unsafe {
        RegGetValueW(
            key,
            null(),
            field.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut bytes,
        )
    };
    let parsed = if query_len == ERROR_SUCCESS && (2..=64).contains(&bytes) && bytes % 2 == 0 {
        let mut buf = vec![0u16; bytes as usize / 2];
        let query_val = unsafe {
            RegGetValueW(
                key,
                null(),
                field.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if query_val == ERROR_SUCCESS {
            let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
            let raw = OsString::from_wide(&buf[..end]).to_string_lossy().into_owned();
            match raw.trim() {
                "1" | "true" | "True" => true,
                "0" | "false" | "False" => false,
                _ => default,
            }
        } else {
            default
        }
    } else {
        default
    };
    unsafe { RegCloseKey(key) };
    parsed
}

fn save_appearance_bool(name: &str, value: bool) -> Result<(), String> {
    use windows_sys::Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{
            RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
            REG_SZ,
        },
    };
    let mut key: HKEY = null_mut();
    let result = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            wide(APPEARANCE_KEY).as_ptr(),
            0,
            null(),
            0,
            KEY_SET_VALUE,
            null(),
            &mut key,
            null_mut(),
        )
    };
    if result != ERROR_SUCCESS || key.is_null() {
        return Err(format!("无法打开本机外观设置（{result}）。"));
    }
    let data = wide(if value { "1" } else { "0" });
    let rc = unsafe {
        RegSetValueExW(
            key,
            wide(name).as_ptr(),
            0,
            REG_SZ,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        )
    };
    unsafe { RegCloseKey(key) };
    if rc != ERROR_SUCCESS {
        return Err(format!("无法保存本机外观设置（{rc}）。"));
    }
    Ok(())
}

pub(crate) fn load_matte_transparent() -> bool {
    load_appearance_bool("MatteTransparent", true)
}

pub(crate) fn save_matte_transparent(value: bool) -> Result<(), String> {
    save_appearance_bool("MatteTransparent", value)
}

pub(crate) fn load_matte_reduced_motion() -> bool {
    load_appearance_bool("MatteReducedMotion", false)
}

pub(crate) fn save_matte_reduced_motion(value: bool) -> Result<(), String> {
    save_appearance_bool("MatteReducedMotion", value)
}

#[cfg(test)]
mod matte_theme_default_tests {
    use super::{parse_matte_theme_or_default, MatteTheme};

    #[test]
    fn default_matte_theme_is_dark_and_light_remains_selectable() {
        assert_eq!(parse_matte_theme_or_default(None), MatteTheme::Dark);
        assert_eq!(parse_matte_theme_or_default(Some("")), MatteTheme::Dark);
        assert_eq!(parse_matte_theme_or_default(Some("dark")), MatteTheme::Dark);
        assert_eq!(parse_matte_theme_or_default(Some("light")), MatteTheme::Light);
        assert_eq!(parse_matte_theme_or_default(Some("system")), MatteTheme::System);
    }
}
