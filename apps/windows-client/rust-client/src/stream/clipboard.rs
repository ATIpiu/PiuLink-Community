use crate::native_files::virtual_drag_bridge::{
    place_remote_clipboard_files, read_local_clipboard_hdrop_paths, should_sync_local_hdrop,
    RemoteClipboardFileSpec,
};
use piulink_file_transfer::virtual_drag::{
    is_own_virtual_clipboard_sequence, system_clipboard_has_win_virtual_origin,
    system_clipboard_sequence_number,
};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, TrySendError},
        Arc, Condvar, Mutex, OnceLock,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

use super::{
    display::{self, Lease},
    wait, PromptBridge,
};

const MAXIMUM_TEXT: usize = 32 * 1024;
const POLL: Duration = Duration::from_millis(300);
const REQUEST_TIME: Duration = Duration::from_secs(3);

const PRESENCE_ONLY_PRIVACY_MARKER_FORMATS: [&str; 2] = [
    "ExcludeClipboardContentFromMonitorProcessing",
    "Clipboard Viewer Ignore",
];
const CAN_INCLUDE_IN_CLIPBOARD_HISTORY_FORMAT: &str = "CanIncludeInClipboardHistory";

fn is_can_include_in_clipboard_history_denied(payload: &[u8]) -> bool {
    if payload.len() >= std::mem::size_of::<u32>() {
        u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]) == 0
    } else if !payload.is_empty() {
        payload.iter().all(|&b| b == 0)
    } else {
        false
    }
}

fn evaluate_history_privacy_marker(clipboard_opened: bool, payload: Option<&[u8]>) -> bool {
    if !clipboard_opened {
        // Fail-closed: if CanIncludeInClipboardHistory is present and OpenClipboard fails,
        // treat the clipboard as busy/private so we never leak potentially sensitive text.
        return true;
    }
    payload.is_some_and(is_can_include_in_clipboard_history_denied)
}

fn should_gate_clipboard_sync(privacy_filter: bool, privacy_marked: bool) -> bool {
    privacy_filter && privacy_marked
}

#[cfg(windows)]
fn system_clipboard_privacy_marked() -> bool {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        RegisterClipboardFormatW,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    struct ClipboardCloseGuard;
    impl Drop for ClipboardCloseGuard {
        fn drop(&mut self) {
            unsafe {
                CloseClipboard();
            }
        }
    }

    struct GlobalUnlockGuard(HANDLE);
    impl Drop for GlobalUnlockGuard {
        fn drop(&mut self) {
            unsafe {
                GlobalUnlock(self.0);
            }
        }
    }

    static PRESENCE_IDS: OnceLock<Vec<u32>> = OnceLock::new();
    let presence_ids = PRESENCE_IDS.get_or_init(|| {
        PRESENCE_ONLY_PRIVACY_MARKER_FORMATS
            .iter()
            .filter_map(|name| {
                let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
                let id = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
                (id != 0).then_some(id)
            })
            .collect()
    });
    if presence_ids
        .iter()
        .any(|&id| unsafe { IsClipboardFormatAvailable(id) != 0 })
    {
        return true;
    }

    static HISTORY_ID: OnceLock<u32> = OnceLock::new();
    let history_id = *HISTORY_ID.get_or_init(|| {
        let wide: Vec<u16> = CAN_INCLUDE_IN_CLIPBOARD_HISTORY_FORMAT
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
    });
    if history_id == 0 || unsafe { IsClipboardFormatAvailable(history_id) == 0 } {
        return false;
    }

    unsafe {
        let mut opened = OpenClipboard(std::ptr::null_mut()) != 0;
        if !opened {
            std::thread::yield_now();
            opened = OpenClipboard(std::ptr::null_mut()) != 0;
        }
        if !opened {
            return evaluate_history_privacy_marker(false, None);
        }
        let _close_guard = ClipboardCloseGuard;
        let handle = GetClipboardData(history_id);
        if handle.is_null() {
            return evaluate_history_privacy_marker(true, None);
        }
        let byte_size = GlobalSize(handle);
        if byte_size == 0 {
            return evaluate_history_privacy_marker(true, None);
        }
        let ptr = GlobalLock(handle) as *const u8;
        if ptr.is_null() {
            return evaluate_history_privacy_marker(true, None);
        }
        let _unlock_guard = GlobalUnlockGuard(handle);
        let slice = std::slice::from_raw_parts(ptr, byte_size.min(16));
        evaluate_history_privacy_marker(true, Some(slice))
    }
}

#[cfg(not(windows))]
fn system_clipboard_privacy_marked() -> bool {
    false
}

#[derive(Default)]
struct Cursor {
    local: Option<u32>,
    remote: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Request<'a> {
    session_id: &'a str,
    sequence: Option<u32>,
    text: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    sequence: u32,
    text: Option<String>,
    #[serde(default)]
    files: Option<Vec<RemoteClipboardFileSpec>>,
    #[serde(default)]
    applied: bool,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

const VIRTUAL_CLIPBOARD_JOIN_TIMEOUT: Duration = Duration::from_millis(500);

fn join_thread_bounded(
    handle: JoinHandle<()>,
    done: &Arc<(Mutex<bool>, Condvar)>,
    timeout: Duration,
) -> bool {
    let (lock, cvar) = &**done;
    let deadline = Instant::now() + timeout;
    let mut finished = lock.lock().unwrap_or_else(|e| e.into_inner());
    while !*finished {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let (guard, wait_res) = cvar
            .wait_timeout(finished, remaining)
            .unwrap_or_else(|e| e.into_inner());
        finished = guard;
        if wait_res.timed_out() {
            break;
        }
    }
    let is_done = *finished;
    drop(finished);
    if is_done {
        let _ = handle.join();
        true
    } else {
        // Detach the handle instead of blocking the clipboard sync thread indefinitely.
        drop(handle);
        false
    }
}

/// Owns an active Windows OLE virtual file clipboard session on a dedicated STA thread
/// that continuously pumps Win32/COM messages (`PeekMessageW` + `DispatchMessageW`) so
/// cross-process `OleGetClipboard` / `IDataObject::GetData` calls from Explorer never deadlock.
struct VirtualClipboardPump {
    stop: Arc<AtomicBool>,
    done: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl VirtualClipboardPump {
    fn start(
        host: crate::native_session::PairedHost,
        port: u16,
        files: Vec<RemoteClipboardFileSpec>,
    ) -> Result<(Self, Option<u32>), String> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let done_bg = Arc::clone(&done);
        let (tx, rx) = mpsc::channel::<Result<Option<u32>, String>>();
        let handle = thread::Builder::new()
            .name("piulink-ole-clip-sta".to_string())
            .spawn(move || {
                struct DoneSignal(Arc<(Mutex<bool>, Condvar)>);
                impl Drop for DoneSignal {
                    fn drop(&mut self) {
                        let (lock, cvar) = &*self.0;
                        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
                        cvar.notify_all();
                    }
                }
                let _done_signal = DoneSignal(done_bg);
                match place_remote_clipboard_files(true, host, port, &files) {
                    Ok(mut session) => {
                        let seq = system_clipboard_sequence_number().map(|s| s as u32);
                        let _ = tx.send(Ok(seq));
                        pump_sta_clipboard_until_stopped(&stop_bg, &session);
                        let _ = session.clear();
                    }
                    Err(err) => {
                        let _ = tx.send(Err(err.to_string()));
                    }
                }
            })
            .map_err(|err| format!("spawn OLE clipboard STA thread failed: {err}"))?;
        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(seq)) => Ok((
                Self {
                    stop,
                    done,
                    thread: Some(handle),
                },
                seq,
            )),
            Ok(Err(err)) => {
                stop.store(true, Ordering::Release);
                if !join_thread_bounded(handle, &done, VIRTUAL_CLIPBOARD_JOIN_TIMEOUT) {
                    eprintln!("[piulink-client] WARN: OLE clipboard STA thread did not exit after error; detached");
                }
                Err(err)
            }
            Err(_) => {
                stop.store(true, Ordering::Release);
                if !join_thread_bounded(handle, &done, Duration::from_millis(200)) {
                    eprintln!("[piulink-client] WARN: OLE clipboard STA thread timed out during placement; detached");
                }
                Err("OLE clipboard STA thread timed out during placement".to_string())
            }
        }
    }
}

impl Drop for VirtualClipboardPump {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            if !join_thread_bounded(handle, &self.done, VIRTUAL_CLIPBOARD_JOIN_TIMEOUT) {
                eprintln!("[piulink-client] WARN: OLE clipboard STA thread did not exit on drop within {:?}; detached", VIRTUAL_CLIPBOARD_JOIN_TIMEOUT);
            }
        }
    }
}

#[cfg(windows)]
fn pump_sta_clipboard_until_stopped(
    stop: &AtomicBool,
    session: &piulink_file_transfer::virtual_drag::VirtualFileClipboardSession,
) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MsgWaitForMultipleObjects, PeekMessageW, TranslateMessage, MSG,
        PM_REMOVE, QS_ALLINPUT,
    };
    while !stop.load(Ordering::Acquire) {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if stop.load(Ordering::Acquire) || !session.is_current() {
            break;
        }
        unsafe {
            MsgWaitForMultipleObjects(0, std::ptr::null(), 0, 25, QS_ALLINPUT);
        }
    }
}

#[cfg(not(windows))]
fn pump_sta_clipboard_until_stopped(
    stop: &AtomicBool,
    _session: &piulink_file_transfer::virtual_drag::VirtualFileClipboardSession,
) {
    while !stop.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(25));
    }
}

pub(super) fn sync(
    lease: &Lease<'_>,
    prompts: &PromptBridge<'_>,
    cancel: &AtomicBool,
    privacy_filter: bool,
    file_route: Option<crate::native_files::FileRoute>,
    virtual_file_drag: bool,
) {
    let mut cursor = Cursor::default();
    let mut active_virtual_clipboard: Option<VirtualClipboardPump> = None;
    let (file_tx, file_rx) = mpsc::sync_channel::<Vec<PathBuf>>(4);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            while let Ok(paths) = file_rx.recv() {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                if let Err(err) = crate::native_files::send_dropped_files_on(
                    lease.host,
                    lease.port,
                    file_route,
                    &paths,
                    -1.0,
                    -1.0,
                    cancel,
                    |_progress| {},
                ) {
                    eprintln!("[piulink-client] WARN: local CF_HDROP clipboard sync failed: {err}");
                    prompts.notify_toast(&format!("剪贴板文件同步失败：{err}"));
                }
            }
        });

        while !cancel.load(Ordering::Acquire) {
            match poll(
                &mut cursor,
                &mut active_virtual_clipboard,
                lease,
                prompts,
                &file_tx,
                cancel,
                privacy_filter,
                virtual_file_drag,
            ) {
                Ok(true) => {}
                Ok(false) => break,
                Err(()) if cancel.load(Ordering::Acquire) => break,
                Err(()) => {}
            }
            if wait(cancel, POLL).is_err() {
                break;
            }
        }
        drop(file_tx);
    });
    drop(active_virtual_clipboard);
}

#[allow(clippy::too_many_arguments)]
fn poll(
    cursor: &mut Cursor,
    active_virtual_clipboard: &mut Option<VirtualClipboardPump>,
    lease: &Lease<'_>,
    prompts: &PromptBridge<'_>,
    file_tx: &mpsc::SyncSender<Vec<PathBuf>>,
    cancel: &AtomicBool,
    privacy_filter: bool,
    virtual_file_drag: bool,
) -> Result<bool, ()> {
    let deadline = Some(Instant::now() + REQUEST_TIME);
    let status = prompts
        .ask("clipboard", "", "", "", None, None, cancel, deadline)
        .map_err(|_| ())?;
    let Some(current) = status.sequence else {
        return Ok(true);
    };
    let previous = *cursor.local.get_or_insert(current);
    let privacy_gated = should_gate_clipboard_sync(privacy_filter, system_clipboard_privacy_marked());
    let mut non_text = privacy_gated;
    let mut pending = None;
    if cursor.remote.is_some() && current != previous {
        if privacy_gated {
            // Privacy protection is enabled and the local clipboard carries a sensitive marker:
            // advance the local cursor without reading or uploading the secret.
            cursor.local = Some(current);
        } else {
            let mut snapshot = prompts
                .ask(
                    "clipboard",
                    "",
                    "",
                    "",
                    Some(previous),
                    None,
                    cancel,
                    deadline,
                )
                .map_err(|_| ())?;
            let Some(sequence) = snapshot.sequence else {
                return Ok(true);
            };
            if let Some(text) = snapshot
                .text
                .take()
                .map(Zeroizing::new)
                .filter(|text| valid(text))
            {
                pending = Some((sequence, text));
            } else if sequence != previous {
                cursor.local = Some(sequence);
                non_text = true;
                if should_sync_local_hdrop(
                    virtual_file_drag,
                    system_clipboard_has_win_virtual_origin(),
                    is_own_virtual_clipboard_sequence(u64::from(sequence)),
                ) && lease.port != 0
                {
                    let paths = read_local_clipboard_hdrop_paths();
                    if !paths.is_empty() {
                        match file_tx.try_send(paths) {
                            Ok(()) => {}
                            Err(TrySendError::Full(_)) => {
                                prompts.notify_toast("已有剪贴板文件正在后台同步，请稍后再试。");
                            }
                            Err(TrySendError::Disconnected(_)) => {}
                        }
                    }
                }
            }
        }
    }
    let request = Request {
        session_id: &lease.id,
        sequence: cursor.remote,
        text: pending.as_ref().map(|(_, value)| value.as_str()),
    };
    let response = display::post(
        lease,
        "/v1/displays/clipboard",
        &request,
        MAXIMUM_TEXT * 6 + 256,
        Instant::now() + REQUEST_TIME,
        Some(cancel),
    )
    .map_err(|_| ())?;
    if response.status == 404 {
        return Ok(false);
    }
    if !matches!(response.status, 200..=299) {
        return Ok(true);
    }
    let body = Zeroizing::new(response.body);
    let received: Snapshot = display::parse(&body).map_err(|_| ())?;
    let suppress_remote_apply =
        non_text || should_gate_clipboard_sync(privacy_filter, system_clipboard_privacy_marked());
    apply_snapshot_with_files(
        cursor,
        pending.as_ref().map(|(sequence, _)| *sequence),
        suppress_remote_apply,
        virtual_file_drag,
        &received,
        |text, local| {
            let result = prompts
                .ask(
                    "clipboard",
                    "",
                    "",
                    "",
                    local,
                    Some(text),
                    cancel,
                    Some(Instant::now() + REQUEST_TIME),
                )
                .map_err(|_| ())?;
            Ok((result.sequence, result.applied))
        },
        |files| {
            // Stop any prior STA clipboard pump before replacing clipboard ownership.
            *active_virtual_clipboard = None;
            match VirtualClipboardPump::start(lease.host.clone(), lease.port, files.to_vec()) {
                Ok((pump, seq)) => {
                    *active_virtual_clipboard = Some(pump);
                    Ok(seq)
                }
                Err(err) => {
                    eprintln!(
                        "[piulink-client] WARN: remote virtual file clipboard placement failed: {err}"
                    );
                    Err(())
                }
            }
        },
    )
}

#[cfg(test)]
fn apply_snapshot(
    cursor: &mut Cursor,
    pending_sequence: Option<u32>,
    non_text: bool,
    received: &Snapshot,
    apply_remote: impl FnMut(&str, Option<u32>) -> Result<(Option<u32>, bool), ()>,
) -> Result<bool, ()> {
    apply_snapshot_with_files(
        cursor,
        pending_sequence,
        non_text,
        false,
        received,
        apply_remote,
        |_| Ok(None),
    )
}

fn apply_snapshot_with_files(
    cursor: &mut Cursor,
    pending_sequence: Option<u32>,
    non_text: bool,
    virtual_file_drag: bool,
    received: &Snapshot,
    mut apply_remote: impl FnMut(&str, Option<u32>) -> Result<(Option<u32>, bool), ()>,
    mut apply_remote_files: impl FnMut(&[RemoteClipboardFileSpec]) -> Result<Option<u32>, ()>,
) -> Result<bool, ()> {
    if received.text.as_ref().is_some_and(|text| !valid(text))
        || (received.applied && (pending_sequence.is_none() || received.text.is_some()))
    {
        return Err(());
    }
    if let Some(sequence) = pending_sequence {
        if received.applied {
            cursor.local = Some(sequence);
        }
    } else if !non_text && cursor.remote.is_some_and(|last| last != received.sequence) {
        let remote_files = received
            .files
            .as_deref()
            .filter(|files| virtual_file_drag && !files.is_empty());
        if let Some(files) = remote_files {
            match apply_remote_files(files) {
                Ok(seq) => {
                    if let Some(seq) = seq {
                        cursor.local = Some(seq);
                    }
                }
                Err(()) => {
                    // Virtual file mounting failed: do NOT advance cursor.remote so the next
                    // poll automatically retries mounting the remote files.
                    return Ok(true);
                }
            }
        } else if let Some(text) = &received.text {
            let (Some(sequence), applied) = apply_remote(text, cursor.local)? else {
                return Ok(true);
            };
            if applied {
                cursor.local = Some(sequence);
            }
        }
    }
    cursor.remote = Some(received.sequence);
    Ok(true)
}

fn valid(text: &str) -> bool {
    !text.contains('\0') && text.encode_utf16().take(MAXIMUM_TEXT + 1).count() <= MAXIMUM_TEXT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simultaneous_copy_advances_remote_cursor_without_deadlocking() {
        let mut cursor = Cursor {
            local: Some(10),
            remote: Some(5),
        };
        let rejected = Snapshot {
            sequence: 6,
            text: Some("host-text".into()),
            files: None,
            applied: false,
        };
        let mut remote_applied = false;
        assert_eq!(
            apply_snapshot(&mut cursor, Some(11), false, &rejected, |_, _| {
                remote_applied = true;
                Ok((Some(12), true))
            }),
            Ok(true)
        );
        assert!(!remote_applied);
        assert_eq!(cursor.local, Some(10));
        assert_eq!(cursor.remote, Some(6));

        // Next poll retries local sequence 11 with updated remote sequence 6 and succeeds.
        let accepted = Snapshot {
            sequence: 7,
            text: None,
            files: None,
            applied: true,
        };
        assert_eq!(
            apply_snapshot(&mut cursor, Some(11), false, &accepted, |_, _| {
                remote_applied = true;
                Ok((Some(12), true))
            }),
            Ok(true)
        );
        assert_eq!(cursor.local, Some(11));
        assert_eq!(cursor.remote, Some(7));
    }

    #[test]
    fn client_to_host_copy_advances_remote_cursor_and_does_not_echo_overwrite() {
        let mut cursor = Cursor {
            local: Some(10),
            remote: Some(5),
        };
        let accepted = Snapshot {
            sequence: 6,
            text: None,
            files: None,
            applied: true,
        };
        assert_eq!(
            apply_snapshot(&mut cursor, Some(11), false, &accepted, |_, _| {
                panic!("must not apply remote when local upload succeeded");
            }),
            Ok(true)
        );
        assert_eq!(cursor.local, Some(11));
        assert_eq!(cursor.remote, Some(6));

        // Subsequent poll sees the same remote sequence 6 and must NOT echo-overwrite local clipboard.
        let echo = Snapshot {
            sequence: 6,
            text: Some("client-text".into()),
            files: None,
            applied: false,
        };
        let mut echoed = false;
        assert_eq!(
            apply_snapshot(&mut cursor, None, false, &echo, |_, _| {
                echoed = true;
                Ok((Some(12), true))
            }),
            Ok(true)
        );
        assert!(!echoed);
        assert_eq!(cursor.local, Some(11));
        assert_eq!(cursor.remote, Some(6));
    }

    #[test]
    fn remote_to_client_copy_applies_and_updates_both_cursors() {
        let mut cursor = Cursor {
            local: Some(10),
            remote: Some(5),
        };
        let remote = Snapshot {
            sequence: 6,
            text: Some("from-host".into()),
            files: None,
            applied: false,
        };
        let mut seen = None;
        assert_eq!(
            apply_snapshot(&mut cursor, None, false, &remote, |text, local| {
                seen = Some((text.to_owned(), local));
                Ok((Some(11), true))
            }),
            Ok(true)
        );
        assert_eq!(seen, Some(("from-host".into(), Some(10))));
        assert_eq!(cursor.local, Some(11));
        assert_eq!(cursor.remote, Some(6));
    }

    #[test]
    fn privacy_gate_blocks_bidirectional_sync_when_enabled_and_marked() {
        assert!(should_gate_clipboard_sync(true, true));
        assert!(!should_gate_clipboard_sync(true, false));
        assert!(!should_gate_clipboard_sync(false, true));
        assert!(!should_gate_clipboard_sync(false, false));

        // When privacy gate is active, remote text must NOT overwrite the local privacy-marked
        // clipboard, while the remote cursor still advances to avoid spinning.
        let mut cursor = Cursor {
            local: Some(10),
            remote: Some(5),
        };
        let remote = Snapshot {
            sequence: 6,
            text: Some("from-host".into()),
            files: None,
            applied: false,
        };
        let mut applied_remote = false;
        assert_eq!(
            apply_snapshot(
                &mut cursor,
                None,
                should_gate_clipboard_sync(true, true),
                &remote,
                |_, _| {
                    applied_remote = true;
                    Ok((Some(11), true))
                },
            ),
            Ok(true)
        );
        assert!(!applied_remote);
        assert_eq!(cursor.local, Some(10));
        assert_eq!(cursor.remote, Some(6));
    }

    #[test]
    fn parses_host_structured_clipboard_snapshot_json() {
        let host_payload = br#"{
            "status": "accepted",
            "accepted": true,
            "available": true,
            "applied": false,
            "sequence": 4,
            "text": "synced-text",
            "updatedAt": "2026-12-13T15:00:00Z"
        }"#;
        let parsed: Snapshot = display::parse(host_payload).expect("structured host snapshot");
        assert_eq!(parsed.sequence, 4);
        assert_eq!(parsed.text.as_deref(), Some("synced-text"));
        assert!(!parsed.applied);
    }

    #[test]
    fn can_include_in_clipboard_history_only_blocks_dword_zero() {
        assert!(is_can_include_in_clipboard_history_denied(&0u32.to_le_bytes()));
        assert!(!is_can_include_in_clipboard_history_denied(&1u32.to_le_bytes()));
        assert!(!is_can_include_in_clipboard_history_denied(&[]));
    }

    #[test]
    fn remote_file_clipboard_metadata_routes_to_virtual_clipboard_when_enabled() {
        let payload = br#"{
            "sequence": 9,
            "text": null,
            "files": [
                {
                    "path": "C:\\Users\\host\\Desktop\\demo.zip",
                    "name": "demo.zip",
                    "size": 4096,
                    "modifiedUnixSecs": 1700000000
                }
            ],
            "applied": false
        }"#;
        let snapshot: Snapshot = display::parse(payload).expect("parse remote file snapshot");
        assert_eq!(snapshot.files.as_ref().map(Vec::len), Some(1));

        // Enabled: places virtual files and updates both cursors without invoking text apply.
        let mut cursor = Cursor {
            local: Some(20),
            remote: Some(8),
        };
        let mut placed_names = Vec::new();
        let mut text_called = false;
        assert_eq!(
            apply_snapshot_with_files(
                &mut cursor,
                None,
                false,
                true,
                &snapshot,
                |_, _| {
                    text_called = true;
                    Ok((Some(21), true))
                },
                |files| {
                    placed_names = files.iter().map(|f| f.name.clone()).collect();
                    Ok(Some(25))
                },
            ),
            Ok(true)
        );
        assert!(!text_called);
        assert_eq!(placed_names, vec!["demo.zip"]);
        assert_eq!(cursor.local, Some(25));
        assert_eq!(cursor.remote, Some(9));

        // Disabled: ignores remote files metadata and preserves normal text clipboard fallback.
        let mut cursor_disabled = Cursor {
            local: Some(20),
            remote: Some(8),
        };
        let snapshot_with_text = Snapshot {
            sequence: 10,
            text: Some("fallback-text".into()),
            files: snapshot.files.clone(),
            applied: false,
        };
        let mut files_called = false;
        let mut seen_text = None;
        assert_eq!(
            apply_snapshot_with_files(
                &mut cursor_disabled,
                None,
                false,
                false,
                &snapshot_with_text,
                |text, _| {
                    seen_text = Some(text.to_owned());
                    Ok((Some(22), true))
                },
                |_| {
                    files_called = true;
                    Ok(Some(26))
                },
            ),
            Ok(true)
        );
        assert!(!files_called);
        assert_eq!(seen_text.as_deref(), Some("fallback-text"));
        assert_eq!(cursor_disabled.local, Some(22));
        assert_eq!(cursor_disabled.remote, Some(10));
    }

    #[test]
    fn open_clipboard_failure_during_privacy_check_fails_closed() {
        assert!(
            evaluate_history_privacy_marker(false, None),
            "OpenClipboard failure must fail-closed (treat as private/busy)"
        );
        assert!(evaluate_history_privacy_marker(
            true,
            Some(&0u32.to_le_bytes())
        ));
        assert!(!evaluate_history_privacy_marker(
            true,
            Some(&1u32.to_le_bytes())
        ));
        assert!(!evaluate_history_privacy_marker(true, None));
    }

    #[test]
    fn virtual_clipboard_pump_join_is_bounded_and_detaches_on_timeout() {
        // 1. Cooperative thread joins promptly.
        let done_ok = Arc::new((Mutex::new(false), Condvar::new()));
        let done_ok_bg = Arc::clone(&done_ok);
        let h_ok = thread::spawn(move || {
            let (lock, cvar) = &*done_ok_bg;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        });
        assert!(join_thread_bounded(
            h_ok,
            &done_ok,
            Duration::from_millis(500)
        ));

        // 2. Hung thread returns false within bounded timeout instead of deadlocking.
        let done_hung = Arc::new((Mutex::new(false), Condvar::new()));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let release_bg = Arc::clone(&release);
        let h_hung = thread::spawn(move || {
            let (lock, cvar) = &*release_bg;
            let mut g = lock.lock().unwrap();
            while !*g {
                g = cvar.wait(g).unwrap();
            }
        });
        let start = Instant::now();
        let joined = join_thread_bounded(h_hung, &done_hung, Duration::from_millis(60));
        let elapsed = start.elapsed();
        assert!(!joined, "hung thread must detach after timeout");
        assert!(
            elapsed < Duration::from_millis(400),
            "bounded join took too long: {elapsed:?}"
        );
        // Cleanly wake the detached test thread.
        let (lock, cvar) = &*release;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }

    #[test]
    fn remote_file_mount_failure_does_not_advance_remote_cursor_and_retries() {
        let payload = br#"{
            "sequence": 9,
            "text": null,
            "files": [
                {
                    "path": "C:\\Users\\host\\Desktop\\retry.zip",
                    "name": "retry.zip",
                    "size": 1024,
                    "modifiedUnixSecs": 1700000000
                }
            ],
            "applied": false
        }"#;
        let snapshot: Snapshot = display::parse(payload).expect("parse snapshot");
        let mut cursor = Cursor {
            local: Some(20),
            remote: Some(8),
        };

        // First attempt fails to mount virtual files -> cursor.remote must remain 8.
        assert_eq!(
            apply_snapshot_with_files(
                &mut cursor,
                None,
                false,
                true,
                &snapshot,
                |_, _| panic!("must not call text apply"),
                |_| Err(()),
            ),
            Ok(true)
        );
        assert_eq!(cursor.remote, Some(8));
        assert_eq!(cursor.local, Some(20));

        // Next poll retries because cursor.remote (8) != snapshot.sequence (9), and succeeds.
        assert_eq!(
            apply_snapshot_with_files(
                &mut cursor,
                None,
                false,
                true,
                &snapshot,
                |_, _| panic!("must not call text apply"),
                |_| Ok(Some(25)),
            ),
            Ok(true)
        );
        assert_eq!(cursor.remote, Some(9));
        assert_eq!(cursor.local, Some(25));
    }
}
