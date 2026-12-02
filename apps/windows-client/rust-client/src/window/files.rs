use super::*;
use crate::{devices, invite, native_files::FileSession};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::Path};
use windows_sys::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST,
    OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};

pub(super) struct DroppedFiles(HDROP);

impl DroppedFiles {
    pub(super) unsafe fn from_message(handle: WPARAM) -> Self {
        Self(handle as HDROP)
    }

    fn paths(&self) -> Result<Vec<PathBuf>, String> {
        if self.0.is_null() {
            return Ok(Vec::new());
        }
        let count = unsafe { DragQueryFileW(self.0, u32::MAX, null_mut(), 0) };
        (0..count)
            .map(|index| {
                let length = unsafe { DragQueryFileW(self.0, index, null_mut(), 0) };
                if length == 0 {
                    return Err("无法读取拖入的文件名。".into());
                }
                let mut name = vec![0; length as usize + 1];
                let copied =
                    unsafe { DragQueryFileW(self.0, index, name.as_mut_ptr(), length + 1) };
                if copied != length {
                    return Err("无法读取完整的拖入路径。".into());
                }
                Ok(PathBuf::from(OsString::from_wide(&name[..length as usize])))
            })
            .collect()
    }
}

impl Drop for DroppedFiles {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { DragFinish(self.0) };
        }
    }
}

impl Window {
    pub(super) unsafe fn send_dropped_files(&mut self, drop: DroppedFiles) {
        if self.closing || self.is_busy() {
            return;
        }
        if self.page != Page::Home {
            self.status("在「远程控制」页选择接收设备后，可把文件拖入窗口。");
            return;
        }
        let Some(device) = self.selected() else {
            self.status("请先选择要接收文件的电脑。");
            return;
        };
        let paths = match drop.paths() {
            Ok(paths) if paths.is_empty() => return,
            Ok(paths) => paths,
            Err(message) => {
                self.status(&message);
                return;
            }
        };
        let target = device.target().to_owned();
        let destination = device.name.clone();
        std::mem::drop(drop);
        if confirm(
            self.root,
            &format!("向「{destination}」发送选中的 {} 个文件？", paths.len()),
        ) {
            self.start_files(target, Some(paths));
        }
    }

    pub(super) unsafe fn file_menu(&mut self) {
        let Some(device) = self.selected() else {
            self.status("请先选择一台电脑。");
            return;
        };
        let target = device.target().to_owned();
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let add = |id, name| AppendMenuW(menu, MF_STRING, id, wide(name).as_ptr());
        add(1, "发送文件…");
        if self.file_receiver.is_some() {
            add(3, "停止接收");
        } else {
            add(2, "接收这台设备的文件");
        }
        add(4, "打开接收文件夹");
        let mut position = RECT::default();
        GetWindowRect(self.controls.file_transfer, &mut position);
        let selected = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_LEFTALIGN,
            position.left,
            position.bottom,
            0,
            self.root,
            null(),
        );
        DestroyMenu(menu);
        match selected {
            1 => match pick_files(self.root) {
                Ok(paths) if paths.is_empty() => {}
                Ok(paths) => self.start_files(target, Some(paths)),
                Err(message) => self.status(&message),
            },
            2 => self.start_files(target, None),
            3 => {
                self.file_receiver = None;
                self.status("已停止接收文件。");
            }
            4 => match inbox().and_then(|folder| {
                std::fs::create_dir_all(&folder)
                    .map_err(|error| format!("无法创建接收目录（{error}）。"))?;
                std::process::Command::new("explorer.exe")
                    .arg(folder)
                    .spawn()
                    .map_err(|error| format!("无法打开接收目录（{error}）。"))
            }) {
                Ok(_) => {}
                Err(message) => self.status(&message),
            },
            _ => {}
        }
    }

    unsafe fn start_files(&mut self, target: String, files: Option<Vec<PathBuf>>) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        self.controls.set_busy(true);
        self.status("正在连接文件传输服务…");
        let window = self.root as usize;
        let sender = self.sender.clone();
        thread::spawn(move || {
            let post = move |message| {
                if sender.send(message).is_ok() {
                    PostMessageW(window as HWND, COMPLETE, 0, 0);
                }
            };
            let report = |message| post(WorkerMessage::FileStatus(message));
            let result = (|| {
                let resolved = devices::routes::resolve_for_stream(&target, &cancel)?;
                let route = resolved.tunnel;
                let tunnel = route.as_ref().and_then(invite::Route::file_route);
                let session = match resolved.paired_peer {
                    Some(host) => FileSession::from_paired(host, tunnel),
                    None => FileSession::open(&resolved.address, tunnel, &cancel),
                }?;
                if cancel.load(Ordering::Relaxed) {
                    return Ok(FileOutcome::Cancelled);
                }
                if let Some(paths) = files {
                    let mut previous = (0, u64::MAX);
                    session.send(&paths, &cancel, |progress| {
                        let percent = if progress.size == 0 {
                            100
                        } else {
                            progress.bytes_sent.saturating_mul(100) / progress.size
                        };
                        let marker = (progress.number, percent / 10);
                        if marker != previous || progress.saved {
                            previous = marker;
                            report(format!(
                                "发送 {}/{} · {} · {}%",
                                progress.number, progress.total_files, progress.name, percent
                            ));
                        }
                    })?;
                    Ok(FileOutcome::Sent)
                } else {
                    let receiver_sender = post.clone();
                    let receiver = session.start_receiver(&inbox()?, &cancel, move |path| {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        receiver_sender(WorkerMessage::FileStatus(format!("已接收 {name}")));
                    })?;
                    Ok(FileOutcome::Listening(ActiveFileReceiver {
                        listener: receiver,
                        _route: route,
                    }))
                }
            })();
            let result =
                if cancel.load(Ordering::Relaxed) && !matches!(&result, Ok(FileOutcome::Sent)) {
                    Ok(FileOutcome::Cancelled)
                } else {
                    result
                };
            post(WorkerMessage::FileFinished(result));
        });
    }

    pub(super) unsafe fn finish_files(&mut self, result: Result<FileOutcome, String>) {
        self.cancel = None;
        if self.closing {
            DestroyWindow(self.root);
            return;
        }
        self.controls.set_busy(false);
        match result {
            Ok(FileOutcome::Sent) => self.status("远端已确认接收文件。"),
            Ok(FileOutcome::Cancelled) => self.status("已取消文件传输。"),
            Ok(FileOutcome::Listening(receiver)) => {
                self.status(&format!(
                    "正在接收文件 · 端口 {} · 下载/PiuLink",
                    receiver.listener.port()
                ));
                self.file_receiver = Some(receiver);
            }
            Err(message) => self.status(&message),
        }
    }
}

fn inbox() -> Result<PathBuf, String> {
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath},
    };
    unsafe {
        let mut path = null_mut();
        if SHGetKnownFolderPath(&FOLDERID_Downloads, 0, null_mut(), &mut path) < 0 || path.is_null()
        {
            return Err("Windows 无法定位当前用户的下载文件夹。".into());
        }
        let length = (0..).take_while(|&index| *path.add(index) != 0).count();
        let downloads = OsString::from_wide(std::slice::from_raw_parts(path, length));
        CoTaskMemFree(path.cast());
        Ok(Path::new(&downloads).join("PiuLink"))
    }
}

unsafe fn pick_files(owner: HWND) -> Result<Vec<PathBuf>, String> {
    let mut names = vec![0u16; 32768];
    let filter = wide("所有文件\0*.*\0");
    let title = wide("选择要发送的文件");
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: names.as_mut_ptr(),
        nMaxFile: names.len() as u32,
        lpstrTitle: title.as_ptr(),
        Flags: OFN_ALLOWMULTISELECT
            | OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if GetOpenFileNameW(&mut dialog) == 0 {
        return match CommDlgExtendedError() {
            0 => Ok(Vec::new()),
            error => Err(format!("无法选择文件（{error:#x}）。")),
        };
    }
    let mut entries = names
        .split(|&unit| unit == 0)
        .take_while(|value| !value.is_empty())
        .map(OsString::from_wide);
    let Some(first) = entries.next() else {
        return Ok(Vec::new());
    };
    let base = PathBuf::from(first);
    let selected: Vec<_> = entries.map(|name| base.join(name)).collect();
    if selected.is_empty() {
        Ok(vec![base])
    } else {
        Ok(selected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::{
        System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
        UI::Shell::DROPFILES,
    };

    #[test]
    fn windows_drop_preserves_multiple_unicode_paths() {
        let files = [r"C:\测试 数据\报告.pdf", r"D:\项目\视频 样片.mp4"];
        let names: Vec<u16> = files
            .iter()
            .flat_map(|path| path.encode_utf16().chain([0]))
            .chain([0])
            .collect();
        let header = size_of::<DROPFILES>();
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE, header + names.len() * size_of::<u16>());
            assert!(!handle.is_null());
            let dropped = DroppedFiles::from_message(handle as WPARAM);
            let storage = GlobalLock(handle).cast::<u8>();
            assert!(!storage.is_null());
            storage.cast::<DROPFILES>().write(DROPFILES {
                pFiles: header as u32,
                fWide: 1,
                ..Default::default()
            });
            std::ptr::copy_nonoverlapping(names.as_ptr(), storage.add(header).cast(), names.len());
            GlobalUnlock(handle);
            assert_eq!(dropped.paths().unwrap(), files.map(PathBuf::from));
        }
    }
}
