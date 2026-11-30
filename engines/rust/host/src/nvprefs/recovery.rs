use super::{
    drs::Drs,
    undo::{RestorePlan, UndoData, MAX_BYTES},
};
use anyhow::{ensure, Context, Result};
use std::{
    ffi::OsString,
    fs::OpenOptions,
    io::{self, Read},
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_ProgramData, SHGetKnownFolderPath, KF_FLAG_DEFAULT},
};
use windows_sys::Win32::{
    Foundation::GENERIC_READ,
    Storage::FileSystem::{
        FileDispositionInfo, GetFileInformationByHandle, SetFileInformationByHandle,
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
    },
};

const OPENGL_PRESENT: u32 = 0x20D6_90F8;
const PRESENT_PREFER_ENABLED: u32 = 1;

fn legacy_undo_path() -> Result<PathBuf> {
    let name = unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramData, KF_FLAG_DEFAULT, None) }?;
    let path = unsafe { OsString::from_wide(name.as_wide()) };
    unsafe { CoTaskMemFree(Some(name.0.cast())) };
    Ok(PathBuf::from(path)
        .join("Sunshine")
        .join("nvprefs_undo.json"))
}

pub(crate) fn restore_legacy_undo() -> Result<()> {
    recover_file(&legacy_undo_path()?, |undo| {
        let Some(record) = &undo.opengl_swapchain else {
            return Ok(());
        };
        ensure!(
            record.our_value == PRESENT_PREFER_ENABLED,
            "unexpected NVIDIA undo owner value"
        );
        let drs = Drs::open()?;
        let base = drs.base_profile()?;
        match record.plan(drs.setting(base, OPENGL_PRESENT)?) {
            RestorePlan::Keep => return Ok(()),
            RestorePlan::Set(value) => drs.set_dword(base, OPENGL_PRESENT, value)?,
            RestorePlan::Remove => drs.delete_setting(base, OPENGL_PRESENT)?,
        }
        drs.save()
    })
}

fn recover_file(path: &Path, restore: impl FnOnce(&UndoData) -> Result<()>) -> Result<()> {
    // Match the old writer's exclusive share mode so a running legacy engine owns its journal.
    let file = match OpenOptions::new()
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).context("opening the legacy NVIDIA undo record"),
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error()).context("checking the legacy NVIDIA undo record");
    }
    ensure!(
        info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) == 0
            && info.nNumberOfLinks == 1,
        "legacy NVIDIA undo record is not a single regular file"
    );
    let mut bytes = Vec::new();
    (&file)
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    let undo = UndoData::parse(&bytes)?;
    restore(&undo)?;
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of_val(&disposition) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error()).context("retiring the legacy NVIDIA undo record");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    #[ignore = "reads the current NVIDIA base profile and the retained legacy journal without restoring"]
    fn nvidia_legacy_record_read_only() -> Result<()> {
        let path = legacy_undo_path()?;
        let bytes = fs::read(&path)?;
        let undo = UndoData::parse(&bytes)?;
        let drs = Drs::open()?;
        let current = drs.setting(drs.base_profile()?, OPENGL_PRESENT)?;
        if let Some(record) = undo.opengl_swapchain {
            ensure!(
                record.our_value == PRESENT_PREFER_ENABLED,
                "unexpected legacy setting"
            );
            eprintln!(
                "NVIDIA base presentation setting {current:?}, recovery plan {:?}",
                record.plan(current)
            );
        }
        assert_eq!(fs::read(path)?, bytes);
        Ok(())
    }

    #[test]
    fn invalid_locked_or_failed_recovery_preserves_the_record() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("nvprefs_undo.json");
        recover_file(&path, |_| panic!("missing undo has no restore operation")).unwrap();
        fs::write(&path, b"{").unwrap();
        assert!(recover_file(&path, |_| panic!("parse failure has no restore operation")).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{");
        let record = br#"{"opengl_swapchain":{"our_value":1,"undo_value":null}}"#;
        fs::write(&path, record).unwrap();
        let locked = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(recover_file(&path, |_| panic!("locked undo has no restore operation")).is_err());
        drop(locked);
        assert!(recover_file(&path, |_| anyhow::bail!("simulated driver failure")).is_err());
        assert_eq!(fs::read(&path).unwrap(), record);
        recover_file(&path, |undo| {
            assert_eq!(undo.opengl_swapchain.as_ref().unwrap().our_value, 1);
            Ok(())
        })
        .unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn shared_file_links_are_rejected_without_touching_either_name() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("nvprefs_undo.json");
        let other = scratch.path().join("other.json");
        fs::write(&other, br#"{"opengl_swapchain":null}"#).unwrap();
        fs::hard_link(&other, &path).unwrap();
        assert!(recover_file(&path, |_| panic!("linked undo has no restore operation")).is_err());
        assert!(path.exists() && other.exists());
    }
}
