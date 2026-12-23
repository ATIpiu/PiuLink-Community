use anyhow::{Context, Result};
use fs2::FileExt;
use serde::Serialize;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_RENAME_INFO, FILE_SHARE_READ, FILE_SHARE_WRITE, FileRenameInfo,
    GetFileInformationByHandle, MoveFileExW, SetFileInformationByHandle,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};

const STATE: &str = "display_device.state";
pub(crate) const MAX_SUPERSEDED_FILES: usize = 10;
pub(crate) const LOCK_RETRY_TIMEOUT: Duration = Duration::from_millis(1500);
const LOCK_RETRY_POLL_INTERVAL: Duration = Duration::from_millis(25);

pub(crate) fn lock_exclusive_with_timeout(file: &File, timeout: Duration) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        match file.try_lock_exclusive() {
            Ok(()) => return Ok(()),
            Err(error) => {
                if Instant::now() >= deadline {
                    return Err(error);
                }
                thread::sleep(LOCK_RETRY_POLL_INTERVAL);
            }
        }
    }
}

pub(crate) fn recovery_dir() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("missing LocalAppData")?)
            .join("PiuLink")
            .join("DisplayRecovery"),
    )
}

pub(crate) fn legacy_recovery_dir() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("missing LocalAppData")?)
            .join("PiuLink")
            .join("RustDisplayModeRecovery"),
    )
}

pub(crate) fn write_atomic_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let dir = path.parent().context("missing recovery directory")?;
    fs::create_dir_all(dir)?;
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut staged, value)?;
    staged.flush()?;
    staged.as_file().sync_all()?;
    let staged = staged.into_temp_path();
    replace_file_write_through(&staged, path)
}

fn replace_file_write_through(source: &Path, destination: &Path) -> Result<()> {
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let source = wide(source);
    let destination = wide(destination);
    if unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io::Error::last_os_error()).context("publishing recovery record");
    }
    Ok(())
}

pub(crate) fn archive_superseded(path: &Path, prefix: &str, max_keep: usize) -> io::Result<()> {
    let name = format!("{prefix}{}.json", uuid::Uuid::new_v4().simple());
    fs::rename(path, path.with_file_name(name))?;
    if let Some(dir) = path.parent() {
        prune_superseded(dir, prefix, max_keep);
    }
    Ok(())
}

fn prune_superseded(dir: &Path, prefix: &str, max_keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<_> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(prefix) && name.ends_with(".json"))
        })
        .map(|entry| {
            let modified = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            (modified, entry.path())
        })
        .collect();
    if files.len() <= max_keep {
        return;
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in files.into_iter().skip(max_keep) {
        let _ = fs::remove_file(path);
    }
}

// The legacy persistence leaf is a recovery artifact. Move it out of the active
// location atomically while retaining its bytes for recovery.
pub fn reset(profile: &Path) -> io::Result<()> {
    let profile = profile.canonicalize()?;
    let root = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&profile)?;
    if file_information(&root)?.dwFileAttributes
        & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
        != FILE_ATTRIBUTE_DIRECTORY
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid display profile",
        ));
    }

    let state = match OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | DELETE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(profile.join(STATE))
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let info = file_information(&state)?;
    if info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || info.nNumberOfLinks != 1
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsafe display persistence file",
        ));
    }
    let name = format!("{STATE}.retired-{}", uuid::Uuid::new_v4().simple());
    rename(&state, &profile.join(name))
}

fn file_information(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The File owns a valid handle and the output accepts one Win32 record.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

fn rename(state: &File, destination: &Path) -> io::Result<()> {
    let name: Vec<_> = destination.as_os_str().encode_wide().chain([0]).collect();
    let name_offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let size = (name_offset + name.len() * 2).max(std::mem::size_of::<FILE_RENAME_INFO>());
    let mut buffer = vec![0u64; size.div_ceil(8)];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // The aligned buffer has room for the header and complete UTF-16 filename.
    // Zero flags disable replacement. The source handle was already verified.
    let ok = unsafe {
        info.write(FILE_RENAME_INFO::default());
        (*info).FileNameLength = ((name.len() - 1) * 2) as u32;
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            buffer.as_mut_ptr().cast::<u8>().add(name_offset).cast(),
            name.len(),
        );
        SetFileInformationByHandle(
            state.as_raw_handle(),
            FileRenameInfo,
            info.cast(),
            size as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_exclusive_with_timeout_waits_for_holder_to_release() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lease.lock");
        let first = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .unwrap();
        first.try_lock_exclusive().unwrap();

        let holder = thread::spawn(move || {
            thread::sleep(Duration::from_millis(80));
            drop(first);
        });

        let second = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .unwrap();
        lock_exclusive_with_timeout(&second, Duration::from_secs(1))
            .expect("lock_exclusive_with_timeout must succeed once holder drops");
        holder.join().unwrap();
    }

    #[test]
    fn native_archive_retires_only_the_active_leaf() {
        let profile = tempfile::tempdir().unwrap();
        let state = profile.path().join(STATE);
        assert!(reset(profile.path()).is_ok());
        std::fs::write(&state, b"retained fixture").unwrap();
        reset(profile.path()).unwrap();
        assert!(!state.exists());
        let archive = std::fs::read_dir(profile.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read(archive.path()).unwrap(), b"retained fixture");
    }
}
