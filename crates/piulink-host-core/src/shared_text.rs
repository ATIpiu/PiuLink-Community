//! Pure-Rust port of `apps/windows-host/src/PiuLink.ShareTarget/SharedTextFile.cs`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use uuid::Uuid;

const PREFIX: &str = "PiuLink-text-";
const SUFFIX: &str = ".txt";
const EXPIRATION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub fn local_data_dir() -> PathBuf {
    if let Ok(val) = std::env::var("PIULINK_PROFILE_LOCALAPPDATA") {
        if !val.is_empty() {
            return PathBuf::from(val);
        }
    }
    if let Ok(val) = std::env::var("LOCALAPPDATA") {
        if !val.is_empty() {
            return PathBuf::from(val);
        }
    }
    std::env::temp_dir()
}

pub fn shared_text_folder_in(local_data: &Path) -> PathBuf {
    local_data.join("PiuLink").join("shared-text")
}

pub fn shared_text_folder() -> PathBuf {
    shared_text_folder_in(&local_data_dir())
}

pub fn path_for_in(local_data: &Path, id: Uuid) -> PathBuf {
    shared_text_folder_in(local_data).join(format!("{PREFIX}{}{SUFFIX}", id.simple()))
}

pub fn path_for(id: Uuid) -> PathBuf {
    path_for_in(&local_data_dir(), id)
}

fn ensure_no_reparse_in_shared_text_ancestry(local_data: &Path) -> io::Result<PathBuf> {
    let piulink_dir = local_data.join("PiuLink");
    if let Ok(meta) = fs::symlink_metadata(&piulink_dir) {
        if is_reparse_point(&meta) || !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Refusing to traverse reparse point in PiuLink data directory.",
            ));
        }
    }
    let folder = piulink_dir.join("shared-text");
    if let Ok(meta) = fs::symlink_metadata(&folder) {
        if is_reparse_point(&meta) || !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Refusing to traverse reparse point in shared-text directory.",
            ));
        }
    }
    Ok(folder)
}

pub fn create_shared_text_in(local_data: &Path, text: &str) -> io::Result<Uuid> {
    use std::io::Write;
    let folder = ensure_no_reparse_in_shared_text_ancestry(local_data)?;
    fs::create_dir_all(&folder)?;
    // Re-check after creation to guard against race.
    let _ = ensure_no_reparse_in_shared_text_ancestry(local_data)?;
    let id = Uuid::new_v4();
    let target = path_for_in(local_data, id);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)?;
    if let Err(err) = file.write_all(text.as_bytes()).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&target);
        return Err(err);
    }
    Ok(id)
}

pub fn create_shared_text(text: &str) -> io::Result<Uuid> {
    create_shared_text_in(&local_data_dir(), text)
}

pub fn read_shared_text_in(local_data: &Path, id: Uuid) -> io::Result<String> {
    let _ = ensure_no_reparse_in_shared_text_ancestry(local_data)?;
    let target = path_for_in(local_data, id);
    let meta = fs::symlink_metadata(&target)?;
    if is_reparse_point(&meta) || !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Refusing to read reparse point shared-text file.",
        ));
    }
    fs::read_to_string(&target)
}

pub fn read_shared_text(id: Uuid) -> io::Result<String> {
    read_shared_text_in(&local_data_dir(), id)
}

pub fn delete_shared_text_in(local_data: &Path, id: Uuid) {
    if ensure_no_reparse_in_shared_text_ancestry(local_data).is_err() {
        return;
    }
    let target = path_for_in(local_data, id);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        if !is_reparse_point(&meta) && meta.is_file() {
            let _ = fs::remove_file(target);
        }
    }
}

pub fn delete_shared_text(id: Uuid) {
    delete_shared_text_in(&local_data_dir(), id);
}

/// Checks if a filename stem (without `PiuLink-text-` and `.txt`) is a valid modern or legacy ID.
pub fn is_valid_shared_text_stem(stem: &str) -> bool {
    let bytes = stem.as_bytes();
    let legacy = bytes.len() == 48
        && bytes[8] == b'-'
        && bytes[15] == b'-'
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[9..15].iter().all(u8::is_ascii_digit);
    let guid_part = if legacy { &stem[16..] } else { stem };
    guid_part.len() == 32
        && guid_part.bytes().all(|b| b.is_ascii_hexdigit())
        && Uuid::parse_str(guid_part).is_ok()
}

pub fn prune_expired_in(local_data: &Path, now: SystemTime) -> usize {
    let Ok(folder) = ensure_no_reparse_in_shared_text_ancestry(local_data) else {
        return 0;
    };
    let Ok(folder_meta) = fs::symlink_metadata(&folder) else {
        return 0;
    };
    if !folder_meta.is_dir() || is_reparse_point(&folder_meta) {
        return 0;
    }
    let cutoff = now.checked_sub(EXPIRATION).unwrap_or(SystemTime::UNIX_EPOCH);
    let Ok(entries) = fs::read_dir(&folder) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(rest) = name.strip_prefix(PREFIX) else {
            continue;
        };
        let Some(stem) = rest.strip_suffix(SUFFIX) else {
            continue;
        };
        if !is_valid_shared_text_stem(stem) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_reparse_point(&meta) {
            continue;
        }
        if let Ok(modified) = meta.modified() {
            if modified < cutoff && fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

pub fn prune_expired() -> usize {
    prune_expired_in(&local_data_dir(), SystemTime::now())
}

#[cfg(windows)]
pub(crate) fn is_reparse_point(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
pub(crate) fn is_reparse_point(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}
