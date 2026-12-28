use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::null,
};
use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
    Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH},
};
use zeroize::{Zeroize, Zeroizing};

const VERSION: &[u8] = b"PIULINK-ACCESS-PWD\0\x01";
const ENTROPY: &[u8] = b"ATIPiu Labs/PiuLink Windows/Remembered access password/1";
const SEALED_LIMIT: usize = 8 * 1024;
const MAX_PASSWORD_CHARS: usize = 128;

pub(crate) struct PasswordStore {
    directory: PathBuf,
}

impl PasswordStore {
    pub(crate) fn local() -> Result<Self, String> {
        let local = std::env::var_os("LOCALAPPDATA")
            .filter(|path| !path.is_empty())
            .ok_or("无法找到 Windows 本地应用数据目录。")?;
        Ok(Self {
            directory: PathBuf::from(local)
                .join("ATIPiu Labs")
                .join("PiuLink Client")
                .join("access_passwords"),
        })
    }

    #[cfg(test)]
    pub(crate) fn for_test(directory: PathBuf) -> Self {
        Self { directory }
    }

    fn normalize_key(host_key: &str) -> Option<String> {
        let trimmed = host_key.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }

    fn key_digest(normalized: &str) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(normalized.as_bytes());
        hasher.finalize().into()
    }

    fn path(&self, host_key: &str) -> Option<(PathBuf, [u8; 32])> {
        let normalized = Self::normalize_key(host_key)?;
        let digest = Self::key_digest(&normalized);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        Some((self.directory.join(format!("{hex}.bin")), digest))
    }

    pub(crate) fn has(&self, host_key: &str) -> bool {
        let Some((path, _)) = self.path(host_key) else {
            return false;
        };
        let mut version = [0_u8; VERSION.len()];
        File::open(path)
            .ok()
            .is_some_and(|mut f| f.read_exact(&mut version).is_ok() && version == VERSION)
    }

    pub(crate) fn load(&self, host_key: &str) -> Option<Zeroizing<String>> {
        let (path, digest) = self.path(host_key)?;
        let bytes = read_bounded(&path, SEALED_LIMIT).ok()??;
        let payload = bytes.strip_prefix(VERSION)?;
        let plain = dpapi(payload, false).ok()?;
        if plain.len() <= 32 || plain[..32] != digest {
            return None;
        }
        let text = String::from_utf8(plain[32..].to_vec()).ok()?;
        let text = Zeroizing::new(text);
        if !valid_password(&text) {
            return None;
        }
        Some(text)
    }

    pub(crate) fn save(&self, host_key: &str, password: &str) -> Result<(), String> {
        let trimmed = password.trim();
        if !valid_password(trimmed) {
            return Err("连接密码不能为空、包含控制字符或超过 128 个字符。".into());
        }
        let (path, digest) = self
            .path(host_key)
            .ok_or_else(|| "主机标识无效，无法记住密码。".to_owned())?;
        let parent = path.parent().ok_or("无法定位记住密码目录。")?;
        fs::create_dir_all(parent).map_err(|_| "无法创建记住密码目录。".to_owned())?;
        let mut plain = Zeroizing::new(Vec::with_capacity(32 + trimmed.len()));
        plain.extend_from_slice(&digest);
        plain.extend_from_slice(trimmed.as_bytes());
        let sealed = dpapi(&plain, true)?;
        let mut file_bytes = Vec::with_capacity(VERSION.len() + sealed.len());
        file_bytes.extend_from_slice(VERSION);
        file_bytes.extend_from_slice(&sealed);
        write_atomic(&path, &file_bytes)
    }

    pub(crate) fn remove(&self, host_key: &str) {
        let Some((path, _)) = self.path(host_key) else {
            return;
        };
        let _ = fs::remove_file(path);
    }
}

fn valid_password(value: &str) -> bool {
    let count = value.chars().count();
    count > 0 && count <= MAX_PASSWORD_CHARS && !value.chars().any(|c| c.is_control())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temp = path.with_extension(format!("tmp.{}", Uuid::new_v4().simple()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|_| "无法写入记住密码文件。".to_owned())?;
    let written = file
        .write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| "无法刷新记住密码文件。".to_owned());
    drop(file);
    if let Err(err) = written {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    let from = wide(temp.as_os_str());
    let to = wide(path.as_os_str());
    let moved = unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if moved == 0 {
        let _ = fs::remove_file(&temp);
        return Err("无法保存记住密码文件。".into());
    }
    Ok(())
}

fn read_bounded(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, String> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("无法读取记住密码文件。".into()),
    };
    let mut out = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        let n = file
            .read(&mut chunk)
            .map_err(|_| "读取记住密码文件失败。".to_owned())?;
        if n == 0 {
            return Ok(Some(out));
        }
        if out.len() + n > limit {
            return Err("记住密码文件大小超出限制。".into());
        }
        out.extend_from_slice(&chunk[..n]);
    }
}

fn wide(path: &OsStr) -> Vec<u16> {
    path.encode_wide().chain([0]).collect()
}

fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    }
}

fn dpapi(bytes: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>, String> {
    if bytes.is_empty() || bytes.len() > SEALED_LIMIT {
        return Err("密码长度无效。".into());
    }
    let input = blob(bytes);
    let entropy = blob(ENTROPY);
    let mut output = CRYPT_INTEGER_BLOB::default();
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &input,
                null(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 || output.pbData.is_null() {
        return Err("DPAPI 密码加解密失败。".into());
    }
    let bytes = unsafe {
        let slice = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = (slice.len() <= SEALED_LIMIT).then(|| Zeroizing::new(slice.to_vec()));
        slice.zeroize();
        LocalFree(output.pbData.cast());
        result
    };
    bytes.ok_or_else(|| "密码长度超出限制。".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_store_roundtrip_and_remove() {
        let dir = std::env::temp_dir().join(format!("piulink-pwd-store-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let store = PasswordStore::for_test(dir.clone());

        assert!(!store.has("host-alpha"));
        assert!(store.load("host-alpha").is_none());

        store.save("Host-Alpha", "Pass1234!").unwrap();
        assert!(store.has("host-alpha"));
        assert_eq!(store.load("host-alpha").unwrap().as_str(), "Pass1234!");
        assert!(store.load("host-beta").is_none());

        store.remove("host-alpha");
        assert!(!store.has("host-alpha"));
        assert!(store.load("host-alpha").is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
