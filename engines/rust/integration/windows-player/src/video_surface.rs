use crate::{D3dPresenter, GpuFrame, PresentOutcome, VideoColor};
use std::{
    io,
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const PRESENT_WAIT_TIMEOUT: Duration = Duration::from_secs(2);
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            CombineRgn, CreateRectRgn, DeleteObject, IntersectRect, SetWindowRgn, ValidateRect,
            RGN_DIFF,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
};

pub trait FrameBytes: Send + Sync {
    fn as_bytes(&self) -> &[u8];
}

impl FrameBytes for Vec<u8> {
    fn as_bytes(&self) -> &[u8] {
        self.as_slice()
    }
}

struct BytesSlice(Vec<u8>);

impl FrameBytes for BytesSlice {
    fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Clone)]
struct PendingFrame {
    bytes: Arc<dyn FrameBytes>,
    gpu: Option<GpuFrame>,
    source: (u32, u32),
    serial: u64,
}

struct RenderState {
    pending: Option<PendingFrame>,
    target_size: (u32, u32),
    draw_viewport: Option<(f32, f32, f32, f32)>,
    target_fps: u16,
    vsync: bool,
    monitor_changed: bool,
    layout_dirty: bool,
    stopped: bool,
    request_seq: u64,
    completed_seq: u64,
    on_presented: Option<Arc<dyn Fn(u64, Duration) + Send + Sync>>,
    on_failure: Option<Arc<dyn Fn() + Send + Sync>>,
}

struct RenderShared {
    state: Mutex<RenderState>,
    wake: Condvar,
    done: Condvar,
    failed: AtomicBool,
    painting: AtomicBool,
}

impl RenderShared {
    fn lock_state(&self) -> std::sync::MutexGuard<'_, RenderState> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[derive(Clone)]
pub struct VideoSurfaceHandle {
    shared: Arc<RenderShared>,
}

impl VideoSurfaceHandle {
    pub fn submit_frame(&self, bytes: Arc<dyn FrameBytes>, source: (u32, u32), serial: u64) {
        if self.shared.failed.load(Ordering::Acquire) {
            return;
        }
        let mut state = self.shared.lock_state();
        if state.stopped {
            return;
        }
        state.pending = Some(PendingFrame {
            bytes,
            gpu: None,
            source,
            serial,
        });
        state.request_seq = state.request_seq.wrapping_add(1);
        self.shared.wake.notify_one();
    }

    pub fn submit_gpu_frame(
        &self,
        gpu: GpuFrame,
        fallback_bytes: Arc<dyn FrameBytes>,
        source: (u32, u32),
        serial: u64,
    ) {
        if self.shared.failed.load(Ordering::Acquire) {
            return;
        }
        let mut state = self.shared.lock_state();
        if state.stopped {
            return;
        }
        state.pending = Some(PendingFrame {
            bytes: fallback_bytes,
            gpu: Some(gpu),
            source,
            serial,
        });
        state.request_seq = state.request_seq.wrapping_add(1);
        self.shared.wake.notify_one();
    }

    pub fn set_painting(&self, painting: bool) {
        self.shared.painting.store(painting, Ordering::Release);
    }

    pub fn is_failed(&self) -> bool {
        self.shared.failed.load(Ordering::Acquire)
    }

    pub fn set_callbacks(
        &self,
        on_presented: Arc<dyn Fn(u64, Duration) + Send + Sync>,
        on_failure: Arc<dyn Fn() + Send + Sync>,
    ) {
        let mut state = self.shared.lock_state();
        state.on_presented = Some(on_presented);
        state.on_failure = Some(on_failure);
    }
}

/// A video-only child window. The parent owns playback UI, input and the letterbox rectangle.
pub struct VideoSurface {
    window: HWND,
    shared: Arc<RenderShared>,
    worker: Option<JoinHandle<()>>,
    viewport: RECT,
    visible: bool,
    clip: Option<([i32; 2], [Option<[i32; 4]>; 4])>,
}

impl VideoSurface {
    /// # Safety
    /// Call on the parent's window thread and drop before the parent window is destroyed.
    pub unsafe fn new(parent: HWND, region: RECT, color: VideoColor) -> io::Result<Self> {
        let size = dimensions(region)?;
        if parent.is_null() || IsWindow(parent) == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let name = w!("PiuLinkD3dVideoSurface");
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: name,
            ..Default::default()
        };
        // Registration is shared by every player viewport within this process.
        let _ = RegisterClassW(&class);
        let window = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY | WS_EX_TRANSPARENT,
            name,
            null(),
            WS_CHILD | WS_DISABLED,
            region.left,
            region.top,
            size.0 as i32,
            size.1 as i32,
            parent,
            null_mut(),
            instance,
            null(),
        );
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
        let shared = Arc::new(RenderShared {
            state: Mutex::new(RenderState {
                pending: None,
                target_size: size,
                draw_viewport: None,
                target_fps: 60,
                vsync: false,
                monitor_changed: false,
                layout_dirty: false,
                stopped: false,
                request_seq: 0,
                completed_seq: 0,
                on_presented: None,
                on_failure: None,
            }),
            wake: Condvar::new(),
            done: Condvar::new(),
            failed: AtomicBool::new(false),
            painting: AtomicBool::new(true),
        });
        let (init_tx, init_rx) = mpsc::sync_channel::<io::Result<()>>(1);
        let thread_shared = Arc::clone(&shared);
        let hwnd_raw = window as isize;
        let worker = thread::Builder::new()
            .name("PiuLink D3D11 present".into())
            .spawn(move || {
                let mut presenter = match D3dPresenter::new(
                    windows::Win32::Foundation::HWND(hwnd_raw as _),
                    size,
                    color,
                ) {
                    Ok(presenter) => {
                        let _ = init_tx.send(Ok(()));
                        presenter
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(io::Error::other(err)));
                        return;
                    }
                };
                render_loop(&thread_shared, &mut presenter);
            })
            .map_err(|err| {
                DestroyWindow(window);
                err
            })?;
        match init_rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                {
                    let mut state = shared.lock_state();
                    state.stopped = true;
                    shared.wake.notify_one();
                }
                let _ = worker.join();
                DestroyWindow(window);
                return Err(err);
            }
            Err(_) => {
                let _ = worker.join();
                DestroyWindow(window);
                return Err(io::Error::other("D3D11 present worker exited during init"));
            }
        }
        Ok(Self {
            window,
            shared,
            worker: Some(worker),
            viewport: region,
            visible: false,
            clip: None,
        })
    }

    pub fn handle(&self) -> VideoSurfaceHandle {
        VideoSurfaceHandle {
            shared: Arc::clone(&self.shared),
        }
    }

    pub fn set_target_fps(&self, fps: u16) {
        let mut state = self.shared.lock_state();
        state.target_fps = fps;
        self.shared.wake.notify_one();
    }

    pub fn set_draw_viewport(&self, viewport: Option<(f32, f32, f32, f32)>) {
        let mut state = self.shared.lock_state();
        if state.draw_viewport != viewport {
            state.draw_viewport = viewport;
            state.layout_dirty = true;
            self.shared.wake.notify_one();
        }
    }

    pub fn prepare(
        &mut self,
        region: RECT,
        overlays: [Option<RECT>; 4],
        vsync: bool,
        monitor_changed: bool,
    ) -> io::Result<()> {
        let current_viewport = self.shared.lock_state().draw_viewport;
        self.prepare_with_viewport(
            region,
            overlays,
            current_viewport,
            vsync,
            monitor_changed,
            None,
        )
    }

    pub fn prepare_with_viewport(
        &mut self,
        region: RECT,
        overlays: [Option<RECT>; 4],
        draw_viewport: Option<(f32, f32, f32, f32)>,
        vsync: bool,
        monitor_changed: bool,
        pending_frame: Option<(Option<GpuFrame>, Arc<dyn FrameBytes>, (u32, u32), u64)>,
    ) -> io::Result<()> {
        if self.shared.failed.load(Ordering::Acquire) {
            return Err(io::Error::other("D3D11 present failed"));
        }
        let size = dimensions(region)?;
        let resized = !rect_eq(self.viewport, region);
        if resized {
            if unsafe {
                SetWindowPos(
                    self.window,
                    null_mut(),
                    region.left,
                    region.top,
                    size.0 as i32,
                    size.1 as i32,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            self.viewport = region;
        }
        self.clip_overlays(region, overlays)?;
        if !self.visible {
            unsafe { ShowWindow(self.window, SW_SHOWNOACTIVATE) };
            self.visible = true;
        }
        let mut state = self.shared.lock_state();
        let target_changed = state.target_size != size;
        let viewport_changed = state.draw_viewport != draw_viewport;
        state.target_size = size;
        state.draw_viewport = draw_viewport;
        state.vsync = vsync;
        if monitor_changed {
            state.monitor_changed = true;
        }
        let mut submitted = false;
        if let Some((gpu, bytes, source, serial)) = pending_frame {
            if !state.stopped {
                state.pending = Some(PendingFrame {
                    bytes,
                    gpu,
                    source,
                    serial,
                });
                state.request_seq = state.request_seq.wrapping_add(1);
                submitted = true;
            }
        }
        if resized || target_changed || viewport_changed || monitor_changed {
            state.layout_dirty = true;
        }
        if submitted || state.layout_dirty {
            self.shared.wake.notify_one();
        }
        Ok(())
    }

    pub fn present(&mut self, bytes: &[u8], source: (u32, u32), region: RECT) -> io::Result<()> {
        self.present_with_vsync(bytes, source, region, true)
    }

    pub fn present_with_vsync(
        &mut self,
        bytes: &[u8],
        source: (u32, u32),
        region: RECT,
        vsync: bool,
    ) -> io::Result<()> {
        self.prepare(region, [None; 4], vsync, false)?;
        let size = dimensions(region)?;
        let frame = PendingFrame {
            bytes: Arc::new(BytesSlice(bytes.to_vec())),
            gpu: None,
            source,
            serial: 0,
        };
        let target_seq = {
            let mut state = self.shared.lock_state();
            if self.shared.failed.load(Ordering::Acquire) || state.stopped {
                return Err(io::Error::other("D3D11 present unavailable"));
            }
            state.target_size = size;
            state.vsync = vsync;
            state.pending = Some(frame);
            state.request_seq = state.request_seq.wrapping_add(1);
            let seq = state.request_seq;
            self.shared.wake.notify_one();
            seq
        };
        let deadline = Instant::now() + PRESENT_WAIT_TIMEOUT;
        let mut state = self.shared.lock_state();
        while !state.stopped
            && !self.shared.failed.load(Ordering::Acquire)
            && state.completed_seq < target_seq
        {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "D3D11 present timed out",
                ));
            };
            let (guard, timeout) = self
                .shared
                .done
                .wait_timeout(state, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = guard;
            if timeout.timed_out()
                && !state.stopped
                && !self.shared.failed.load(Ordering::Acquire)
                && state.completed_seq < target_seq
            {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "D3D11 present timed out",
                ));
            }
        }
        if self.shared.failed.load(Ordering::Acquire) {
            return Err(io::Error::other("D3D11 present failed"));
        }
        Ok(())
    }

    pub fn hide(&mut self) {
        unsafe { ShowWindow(self.window, SW_HIDE) };
        self.visible = false;
    }

    pub fn monitor_changed(&mut self) -> io::Result<()> {
        if self.shared.failed.load(Ordering::Acquire) {
            return Err(io::Error::other("D3D11 present failed"));
        }
        let mut state = self.shared.lock_state();
        state.monitor_changed = true;
        state.layout_dirty = true;
        self.shared.wake.notify_one();
        Ok(())
    }

    /// Leave areas occupied by the parent's control and statistics overlays visible.
    pub fn clip_overlays(&mut self, area: RECT, overlays: [Option<RECT>; 4]) -> io::Result<()> {
        let (width, height) = dimensions(area)?;
        let cuts = overlays.map(|overlay| {
            let mut clipped = RECT::default();
            (unsafe { IntersectRect(&mut clipped, &area, &overlay?) } != 0).then(|| {
                [
                    clipped.left - area.left,
                    clipped.top - area.top,
                    clipped.right - area.left,
                    clipped.bottom - area.top,
                ]
            })
        });
        let next = ([width as i32, height as i32], cuts);
        if self.clip == Some(next) || (self.clip.is_none() && cuts == [None; 4]) {
            return Ok(());
        }
        unsafe {
            if cuts == [None; 4] {
                if SetWindowRgn(self.window, null_mut(), 1) == 0 {
                    return Err(io::Error::last_os_error());
                }
                self.clip = None;
                return Ok(());
            }
            let region = CreateRectRgn(0, 0, width as i32, height as i32);
            if region.is_null() {
                return Err(io::Error::last_os_error());
            }
            for [left, top, right, bottom] in cuts.into_iter().flatten() {
                let cut = CreateRectRgn(left, top, right, bottom);
                let result = if cut.is_null() {
                    0
                } else {
                    let result = CombineRgn(region, region, cut, RGN_DIFF);
                    DeleteObject(cut);
                    result
                };
                if result == 0 {
                    DeleteObject(region);
                    return Err(io::Error::last_os_error());
                }
            }
            if SetWindowRgn(self.window, region, 1) == 0 {
                DeleteObject(region);
                return Err(io::Error::last_os_error());
            }
        }
        self.clip = Some(next);
        Ok(())
    }

}

fn render_loop(shared: &RenderShared, presenter: &mut D3dPresenter) {
    let mut last_frame: Option<PendingFrame> = None;
    let mut state = shared.lock_state();
    loop {
        if state.stopped {
            break;
        }
        let next_frame = state.pending.take();
        let dirty = state.layout_dirty;
        let frame_to_draw = if let Some(frame) = next_frame {
            last_frame = Some(frame.clone());
            Some((frame, state.request_seq))
        } else if dirty {
            last_frame
                .as_ref()
                .map(|frame| (frame.clone(), state.request_seq))
        } else {
            None
        };
        let Some((frame, seq)) = frame_to_draw else {
            state = shared
                .wake
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            continue;
        };
        state.layout_dirty = false;
        let target_size = state.target_size;
        let draw_viewport = state.draw_viewport;
        let target_fps = state.target_fps;
        let vsync = state.vsync;
        let monitor_changed = std::mem::take(&mut state.monitor_changed);
        let on_presented = state.on_presented.clone();
        let on_failure = state.on_failure.clone();
        let painting = shared.painting.load(Ordering::Acquire);
        drop(state);

        if !painting {
            state = shared.lock_state();
            state.completed_seq = state.completed_seq.max(seq);
            shared.done.notify_all();
            continue;
        }

        presenter.set_target_fps(target_fps);
        presenter.set_draw_viewport(draw_viewport);
        if monitor_changed {
            let _ = presenter.configure_color_space();
        }
        let present_result = if let Some(gpu) = frame.gpu.as_ref() {
            let gpu_res = presenter.present_gpu_with_vsync(gpu, target_size, vsync);
            if gpu_res.is_ok() {
                gpu_res
            } else {
                let bytes = frame.bytes.as_bytes();
                if !bytes.is_empty() {
                    presenter.present_with_vsync(bytes, frame.source, target_size, vsync)
                } else {
                    gpu_res
                }
            }
        } else {
            presenter.present_with_vsync(frame.bytes.as_bytes(), frame.source, target_size, vsync)
        };
        match present_result {
            Ok(outcome) => {
                dispatch_present_outcome(outcome, frame.serial, on_presented.as_ref());
                state = shared.lock_state();
                state.completed_seq = state.completed_seq.max(seq);
                shared.done.notify_all();
            }
            Err(err) => {
                eprintln!("PiuLink D3D11 present error: {err}");
                shared.failed.store(true, Ordering::Release);
                state = shared.lock_state();
                state.completed_seq = state.completed_seq.max(seq);
                shared.done.notify_all();
                drop(state);
                if let Some(cb) = on_failure {
                    cb();
                }
                break;
            }
        }
    }
}

impl Drop for VideoSurface {
    fn drop(&mut self) {
        {
            let mut state = self.shared.lock_state();
            state.stopped = true;
            self.shared.wake.notify_one();
            self.shared.done.notify_all();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        unsafe { DestroyWindow(self.window) };
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            ValidateRect(window, null());
            0
        }
        _ => DefWindowProcW(window, message, wparam, lparam),
    }
}

fn dispatch_present_outcome(
    outcome: PresentOutcome,
    serial: u64,
    on_presented: Option<&Arc<dyn Fn(u64, Duration) + Send + Sync>>,
) -> bool {
    match outcome {
        PresentOutcome::Presented(blit_duration) => {
            if let Some(cb) = on_presented {
                cb(serial, blit_duration);
            }
            true
        }
        PresentOutcome::Skipped => false,
    }
}

fn rect_eq(a: RECT, b: RECT) -> bool {
    (a.left, a.top, a.right, a.bottom) == (b.left, b.top, b.right, b.bottom)
}

fn dimensions(area: RECT) -> io::Result<(u32, u32)> {
    let width = area.right.saturating_sub(area.left);
    let height = area.bottom.saturating_sub(area.top);
    if !(1..=8192).contains(&width) || !(1..=8192).contains(&height) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok((width as u32, height as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_present_outcome_does_not_invoke_on_presented_callback() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let cb_calls = Arc::clone(&calls);
        let cb: Arc<dyn Fn(u64, Duration) + Send + Sync> = Arc::new(move |serial, dur| {
            cb_calls.lock().unwrap().push((serial, dur));
        });

        assert!(!dispatch_present_outcome(
            PresentOutcome::Skipped,
            42,
            Some(&cb)
        ));
        assert!(calls.lock().unwrap().is_empty());

        let elapsed = Duration::from_millis(3);
        assert!(dispatch_present_outcome(
            PresentOutcome::Presented(elapsed),
            43,
            Some(&cb)
        ));
        assert_eq!(*calls.lock().unwrap(), vec![(43, elapsed)]);
    }

    #[test]
    #[ignore = "requires a DXGI graphics adapter and a Win32 desktop"]
    fn child_presents_and_resizes_without_taking_parent_hit_tests() {
        struct Parent(HWND);

        impl Drop for Parent {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0) };
            }
        }

        unsafe {
            let parent = Parent(CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                320,
                240,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            ));
            assert!(!parent.0.is_null());
            let mut region = RECT {
                left: 16,
                top: 24,
                right: 176,
                bottom: 114,
            };
            let mut surface =
                VideoSurface::new(parent.0, region, VideoColor::Bt709Limited).unwrap();
            let size = (128, 72);
            let black = vec![128; (size.0 * size.1 * 3 / 2) as usize];
            surface.present(&black, size, region).unwrap();
            assert_eq!(
                SendMessageW(surface.window, WM_NCHITTEST, 0, 0),
                HTTRANSPARENT as isize
            );
            region.right += 80;
            region.bottom += 45;
            surface.present(&black, size, region).unwrap();
            surface
                .clip_overlays(
                    region,
                    [
                        Some(RECT {
                            left: 28,
                            top: 30,
                            right: 70,
                            bottom: 42,
                        }),
                        None,
                        Some(RECT {
                            left: 135,
                            top: 103,
                            right: 195,
                            bottom: 130,
                        }),
                        None,
                    ],
                )
                .unwrap();
            use windows_sys::Win32::Graphics::Gdi::{GetWindowRgn, PtInRegion};
            let shape = CreateRectRgn(0, 0, 0, 0);
            assert!(!shape.is_null());
            assert!(GetWindowRgn(surface.window, shape) > 0);
            assert_eq!(PtInRegion(shape, 20, 10), 0);
            assert_eq!(PtInRegion(shape, 130, 90), 0);
            assert_ne!(PtInRegion(shape, 70, 20), 0);
            DeleteObject(shape);
            surface.clip_overlays(region, [None; 4]).unwrap();
            assert!(surface.visible);
            surface.hide();
            assert!(!surface.visible);
        }
    }
}
