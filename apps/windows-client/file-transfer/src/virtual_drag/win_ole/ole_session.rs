use std::{
    ffi::c_void,
    marker::PhantomData,
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use windows_sys::{
    core::BOOL,
    Win32::{
        Foundation::{DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, S_FALSE, S_OK},
        System::{
            Ole::{
                DoDragDrop, OleInitialize, OleIsCurrentClipboard, OleSetClipboard, OleUninitialize,
                DROPEFFECT_COPY, DROPEFFECT_NONE,
            },
            Threading::{AttachThreadInput, GetCurrentThreadId},
        },
    },
};

use super::super::{
    record_virtual_clipboard_sequence, validate_virtual_file_descriptors, RangeReader,
    VirtualClipboardWriteGuard, VirtualFileDescriptor, VirtualFileDragOutcome, VirtualFileError,
};
use super::{
    clipboard_formats::{system_clipboard_has_win_virtual_origin, system_clipboard_sequence_number},
    data_object::{create_virtual_file_data_object, ComDataObjectHandle},
    drop_source::ComDropSourceHandle,
};

const PM_REMOVE: u32 = 0x0001;
const QS_ALLINPUT: u32 = 0x04FF;
const ASYNC_DROP_PUMP_TIMEOUT: Duration = Duration::from_secs(300);

#[repr(C)]
struct Win32Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct Win32Msg {
    hwnd: *mut c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: Win32Point,
    lprivate: u32,
}

#[link(name = "user32")]
extern "system" {
    fn MsgWaitForMultipleObjects(
        ncount: u32,
        phandles: *const *mut c_void,
        fwaitall: BOOL,
        dwmilliseconds: u32,
        dwwakemask: u32,
    ) -> u32;
    fn PeekMessageW(
        lpmsg: *mut Win32Msg,
        hwnd: *mut c_void,
        wmsgfiltermin: u32,
        wmsgfiltermax: u32,
        wremovemsg: u32,
    ) -> BOOL;
    fn TranslateMessage(lpmsg: *const Win32Msg) -> BOOL;
    fn DispatchMessageW(lpmsg: *const Win32Msg) -> isize;
}

// ============================================================================
// STA Thread Guard & ThreadInputAttachGuard
// ============================================================================

/// RAII guard for Windows OLE Single-Threaded Apartment (STA).
/// Must be created and dropped on the same interactive STA thread (`!Send`).
pub struct OleStaGuard {
    _not_send: PhantomData<*const ()>,
}

impl OleStaGuard {
    pub fn enter() -> Result<Self, VirtualFileError> {
        let hr = unsafe { OleInitialize(ptr::null()) };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self {
                _not_send: PhantomData,
            })
        } else {
            Err(VirtualFileError::Platform {
                reason: format!(
                    "OleInitialize failed (HRESULT=0x{:08X}); must run on an interactive STA thread",
                    hr as u32
                ),
            })
        }
    }
}

impl Drop for OleStaGuard {
    fn drop(&mut self) {
        unsafe {
            OleUninitialize();
        }
    }
}

/// Returns the current Win32 thread ID.
pub fn current_os_thread_id() -> Option<u32> {
    let tid = unsafe { GetCurrentThreadId() };
    (tid != 0).then_some(tid)
}

struct ThreadInputAttachGuard {
    sta_tid: u32,
    owner_tid: u32,
    attached: bool,
}

impl ThreadInputAttachGuard {
    fn try_attach(owner_thread_id: Option<u32>) -> Self {
        let sta_tid = unsafe { GetCurrentThreadId() };
        let Some(owner_tid) = owner_thread_id.filter(|&tid| tid != 0 && tid != sta_tid) else {
            return Self {
                sta_tid,
                owner_tid: 0,
                attached: false,
            };
        };
        let attached = unsafe { AttachThreadInput(sta_tid, owner_tid, 1) } != 0;
        Self {
            sta_tid,
            owner_tid,
            attached,
        }
    }
}

impl Drop for ThreadInputAttachGuard {
    fn drop(&mut self) {
        if self.attached {
            unsafe {
                let _ = AttachThreadInput(self.sta_tid, self.owner_tid, 0);
            }
        }
    }
}

// ============================================================================
// VirtualFileClipboardSession & DoDragDrop STA launcher
// ============================================================================

/// Active Windows OLE virtual file clipboard session (`!Send`, bound to its STA thread).
pub struct VirtualFileClipboardSession {
    data_object: ComDataObjectHandle,
    cleared: bool,
    sequence_after_place: Option<u64>,
    _sta_guard: OleStaGuard,
}

impl VirtualFileClipboardSession {
    pub fn clipboard_sequence_after_place(&self) -> Option<u64> {
        self.sequence_after_place
    }

    pub fn is_current(&self) -> bool {
        if self.cleared {
            return false;
        }
        if let (Some(our_seq), Some(cur_seq)) =
            (self.sequence_after_place, system_clipboard_sequence_number())
        {
            if our_seq != cur_seq {
                return false;
            }
        }
        let hr = unsafe { OleIsCurrentClipboard(self.data_object.as_raw()) };
        hr == S_OK && system_clipboard_has_win_virtual_origin()
    }

    pub fn clear(&mut self) -> Result<(), VirtualFileError> {
        if self.cleared {
            return Ok(());
        }
        if self.is_current() {
            let _write_guard = VirtualClipboardWriteGuard::enter();
            let hr = unsafe { OleSetClipboard(ptr::null_mut()) };
            if hr < 0 {
                return Err(VirtualFileError::Platform {
                    reason: format!("OleSetClipboard(NULL) failed (HRESULT=0x{:08X})", hr as u32),
                });
            }
            if let Some(seq) = system_clipboard_sequence_number() {
                record_virtual_clipboard_sequence(seq);
            }
        }
        self.cleared = true;
        Ok(())
    }

    pub fn data_object_raw(&self) -> *mut c_void {
        self.data_object.as_raw()
    }
}

impl Drop for VirtualFileClipboardSession {
    fn drop(&mut self) {
        let _ = self.clear();
    }
}

/// Places a lazy virtual file `IDataObject` onto the Windows OLE clipboard on the current STA thread.
pub fn place_virtual_files_on_clipboard(
    files: Vec<VirtualFileDescriptor>,
    reader: Arc<dyn RangeReader>,
) -> Result<VirtualFileClipboardSession, VirtualFileError> {
    let sta_guard = OleStaGuard::enter()?;
    let data_object = create_virtual_file_data_object(files, reader, true)?;
    let _write_guard = VirtualClipboardWriteGuard::enter();
    let hr = unsafe { OleSetClipboard(data_object.as_raw()) };
    if hr < 0 {
        return Err(VirtualFileError::Platform {
            reason: format!("OleSetClipboard failed (HRESULT=0x{:08X})", hr as u32),
        });
    }
    let sequence_after_place = system_clipboard_sequence_number();
    if let Some(seq) = sequence_after_place {
        record_virtual_clipboard_sequence(seq);
    }
    Ok(VirtualFileClipboardSession {
        data_object,
        cleared: false,
        sequence_after_place,
        _sta_guard: sta_guard,
    })
}

/// Pumps the current STA message loop until `IDataObjectAsyncCapability::EndOperation`
/// clears `in_operation`, cancellation is requested, or the safety timeout expires.
fn pump_async_operation_until_done(
    data_object: &ComDataObjectHandle,
    cancelled: &AtomicBool,
    timeout: Duration,
) {
    let started = Instant::now();
    while data_object.is_in_async_operation() {
        if cancelled.load(Ordering::Acquire) || started.elapsed() >= timeout {
            break;
        }
        unsafe {
            let mut msg: Win32Msg = std::mem::zeroed();
            while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if !data_object.is_in_async_operation()
            || cancelled.load(Ordering::Acquire)
            || started.elapsed() >= timeout
        {
            break;
        }
        let remaining_ms = timeout
            .saturating_sub(started.elapsed())
            .min(Duration::from_millis(25))
            .as_millis() as u32;
        if remaining_ms == 0 {
            break;
        }
        unsafe {
            MsgWaitForMultipleObjects(0, ptr::null(), 0, remaining_ms, QS_ALLINPUT);
        }
    }
}

/// Runs a modal OLE `DoDragDrop` loop on the current STA thread.
pub fn begin_virtual_file_drag_out(
    files: Vec<VirtualFileDescriptor>,
    reader: Arc<dyn RangeReader>,
    cancel_flag: Option<Arc<AtomicBool>>,
) -> Result<VirtualFileDragOutcome, VirtualFileError> {
    let _sta_guard = OleStaGuard::enter()?;
    let file_count = files.len();
    let data_object = create_virtual_file_data_object(files, Arc::clone(&reader), false)?;
    let cancelled = cancel_flag.unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
    let cancelled_for_pump = Arc::clone(&cancelled);
    let drop_source = ComDropSourceHandle::new(cancelled);
    let mut final_effect: u32 = DROPEFFECT_NONE;

    let hr = unsafe {
        DoDragDrop(
            data_object.as_raw(),
            drop_source.raw,
            DROPEFFECT_COPY,
            &mut final_effect,
        )
    };

    if hr == DRAGDROP_S_DROP {
        if data_object.is_in_async_operation() {
            pump_async_operation_until_done(
                &data_object,
                &cancelled_for_pump,
                ASYNC_DROP_PUMP_TIMEOUT,
            );
            if cancelled_for_pump.load(Ordering::Acquire) {
                for idx in 0..file_count {
                    reader.cancel(idx);
                }
            }
        }
        return Ok(if final_effect != DROPEFFECT_NONE {
            VirtualFileDragOutcome::DroppedCopy
        } else {
            VirtualFileDragOutcome::Rejected
        });
    }
    if hr == DRAGDROP_S_CANCEL {
        for idx in 0..file_count {
            reader.cancel(idx);
        }
        return Ok(VirtualFileDragOutcome::Cancelled);
    }

    Err(VirtualFileError::Platform {
        reason: format!("DoDragDrop failed (HRESULT=0x{:08X})", hr as u32),
    })
}

/// Non-blocking handle for an OLE drag-out operation running on a dedicated STA thread.
pub struct VirtualFileDragHandle {
    cancel_flag: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    result_rx: Mutex<Option<mpsc::Receiver<Result<VirtualFileDragOutcome, VirtualFileError>>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl VirtualFileDragHandle {
    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
    }

    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    pub fn try_take_outcome(&self) -> Option<Result<VirtualFileDragOutcome, VirtualFileError>> {
        let mut rx_guard = self.result_rx.lock().ok()?;
        let rx = rx_guard.as_ref()?;
        match rx.try_recv() {
            Ok(outcome) => {
                *rx_guard = None;
                drop(rx_guard);
                self.join_if_finished();
                Some(outcome)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                *rx_guard = None;
                Some(Err(VirtualFileError::Platform {
                    reason: "dedicated OLE STA drag thread exited unexpectedly".to_string(),
                }))
            }
        }
    }

    pub fn wait_outcome(self) -> Result<VirtualFileDragOutcome, VirtualFileError> {
        let rx = self
            .result_rx
            .lock()
            .ok()
            .and_then(|mut g| g.take())
            .ok_or_else(|| VirtualFileError::Platform {
                reason: "drag outcome already consumed".to_string(),
            })?;
        let outcome = rx.recv().map_err(|_| VirtualFileError::Platform {
            reason: "failed waiting for OLE STA drag thread".to_string(),
        })?;
        if let Ok(mut g) = self.thread.lock() {
            if let Some(handle) = g.take() {
                let _ = handle.join();
            }
        }
        outcome
    }

    fn join_if_finished(&self) {
        if !self.is_finished() {
            return;
        }
        if let Ok(mut g) = self.thread.lock() {
            if let Some(handle) = g.take() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for VirtualFileDragHandle {
    fn drop(&mut self) {
        self.cancel();
        self.join_if_finished();
    }
}

/// Spawns `DoDragDrop` on a dedicated Windows STA thread so the UI thread never blocks.
pub fn spawn_virtual_file_drag_out(
    files: Vec<VirtualFileDescriptor>,
    reader: Arc<dyn RangeReader>,
    owner_thread_id: Option<u32>,
) -> Result<VirtualFileDragHandle, VirtualFileError> {
    let validated = validate_virtual_file_descriptors(&files)?;
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();

    let thread_cancel = Arc::clone(&cancel_flag);
    let thread_finished = Arc::clone(&finished);
    let handle = thread::Builder::new()
        .name("piulink-ole-drag-sta".to_string())
        .spawn(move || {
            let _attach_guard = ThreadInputAttachGuard::try_attach(owner_thread_id);
            let outcome = begin_virtual_file_drag_out(validated, reader, Some(thread_cancel));
            thread_finished.store(true, Ordering::SeqCst);
            let _ = tx.send(outcome);
        })
        .map_err(|err| VirtualFileError::Platform {
            reason: format!("failed to spawn OLE STA drag thread: {err}"),
        })?;

    Ok(VirtualFileDragHandle {
        cancel_flag,
        finished,
        result_rx: Mutex::new(Some(rx)),
        thread: Mutex::new(Some(handle)),
    })
}

#[cfg(test)]
mod tests {
    use super::super::data_object::ComDataObjectObj;
    use super::*;

    struct DummyReader;
    impl RangeReader for DummyReader {
        fn read_range(
            &self,
            _file_index: usize,
            _offset: u64,
            _length: usize,
        ) -> Result<Vec<u8>, VirtualFileError> {
            Ok(vec![])
        }

        fn cancel(&self, _file_index: usize) {}
    }

    #[test]
    fn pump_async_operation_waits_until_end_operation_clears_in_operation() {
        let _sta = OleStaGuard::enter().unwrap();
        let files = vec![VirtualFileDescriptor {
            name: "demo.txt".to_string(),
            size: 16,
            mime_type: None,
            modified_unix_secs: None,
        }];
        let data_object =
            create_virtual_file_data_object(files, Arc::new(DummyReader), false).unwrap();
        let raw_obj = data_object.as_raw() as usize;
        unsafe {
            let obj = &*(raw_obj as *const ComDataObjectObj);
            obj.inner.in_operation.store(true, Ordering::Release);
        }
        assert!(data_object.is_in_async_operation());

        let closer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(40));
            unsafe {
                let obj = &*(raw_obj as *const ComDataObjectObj);
                obj.inner.in_operation.store(false, Ordering::Release);
            }
        });
        let cancelled = AtomicBool::new(false);
        let started = Instant::now();
        pump_async_operation_until_done(&data_object, &cancelled, Duration::from_secs(2));
        let elapsed = started.elapsed();
        closer.join().unwrap();

        assert!(!data_object.is_in_async_operation());
        assert!(elapsed >= Duration::from_millis(30));
        assert!(elapsed < Duration::from_secs(1));
    }
}
