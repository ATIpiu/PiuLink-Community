use anyhow::{anyhow, ensure, Result};
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_INFLIGHT_RESERVED_BYTES: u64 = 32 * 1024 * 1024 * 1024;
const MIN_DISK_FREE_BYTES: u64 = 512 * 1024 * 1024;
static INFLIGHT_RESERVED_BYTES: AtomicU64 = AtomicU64::new(0);

pub(super) struct DiskReservation(u64);

impl DiskReservation {
    pub(super) fn acquire(inbox: &Path, bytes: u64) -> Result<Self> {
        let mut prev = INFLIGHT_RESERVED_BYTES.load(Ordering::Acquire);
        loop {
            let next = prev
                .checked_add(bytes)
                .filter(|&v| v <= MAX_INFLIGHT_RESERVED_BYTES)
                .ok_or_else(|| anyhow!("concurrent file transfer disk quota exceeded"))?;
            match INFLIGHT_RESERVED_BYTES.compare_exchange_weak(
                prev,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => prev = actual,
            }
        }
        let guard = Self(bytes);
        if let Some(avail) = available_disk_bytes(inbox) {
            ensure!(
                avail >= bytes.saturating_add(MIN_DISK_FREE_BYTES),
                "insufficient disk space in file inbox"
            );
        }
        Ok(guard)
    }
}

impl Drop for DiskReservation {
    fn drop(&mut self) {
        INFLIGHT_RESERVED_BYTES.fetch_sub(self.0, Ordering::AcqRel);
    }
}

fn available_disk_bytes(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), stat.as_mut_ptr()) };
    if rc != 0 {
        return None;
    }
    let stat = unsafe { stat.assume_init() };
    let block = if stat.f_frsize > 0 {
        stat.f_frsize as u64
    } else {
        stat.f_bsize as u64
    };
    Some((stat.f_bavail as u64).saturating_mul(block))
}

pub(crate) fn sweep_stale_temps(inbox: &Path) {
    let Ok(meta) = fs::symlink_metadata(inbox) else {
        return;
    };
    if !meta.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(inbox) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(text) = name.to_str() else {
            continue;
        };
        let path = entry.path();
        let Ok(item_meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if text.starts_with(".piulink-folder-") && text.ends_with(".tmp") && item_meta.is_dir() {
            let _ = fs::remove_dir_all(&path);
        } else if text.starts_with(".piulink-") && text.ends_with(".tmp") && item_meta.is_file() {
            let _ = fs::remove_file(&path);
        }
    }
}
