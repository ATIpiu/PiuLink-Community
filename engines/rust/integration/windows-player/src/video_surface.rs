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
const SKIPPED_RETRY_INTERVAL: Duration = Duration::from_millis(16);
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
        let was_painting = self.shared.painting.swap(painting, Ordering::AcqRel);
        if painting && !was_painting {
            let mut state = self.shared.lock_state();
            state.layout_dirty = true;
            self.shared.wake.notify_one();
        }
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
                        let _ = init_tx.send(Err(io::Error::other(format!(
                            "[stage=d3d_presenter_new size={}x{} color={color:?}] {err}",
                            size.0, size.1
                        ))));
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

trait PresentBackend {
    fn set_target_fps(&mut self, fps: u16);
    fn set_draw_viewport(&mut self, viewport: Option<(f32, f32, f32, f32)>);
    fn configure_color_space(&mut self);
    fn present_gpu_with_vsync(
        &mut self,
        gpu: &GpuFrame,
        target_size: (u32, u32),
        vsync: bool,
    ) -> io::Result<PresentOutcome>;
    fn present_with_vsync(
        &mut self,
        bytes: &[u8],
        source: (u32, u32),
        target_size: (u32, u32),
        vsync: bool,
    ) -> io::Result<PresentOutcome>;
}

impl PresentBackend for D3dPresenter {
    fn set_target_fps(&mut self, fps: u16) {
        D3dPresenter::set_target_fps(self, fps);
    }

    fn set_draw_viewport(&mut self, viewport: Option<(f32, f32, f32, f32)>) {
        D3dPresenter::set_draw_viewport(self, viewport);
    }

    fn configure_color_space(&mut self) {
        let _ = D3dPresenter::configure_color_space(self);
    }

    fn present_gpu_with_vsync(
        &mut self,
        gpu: &GpuFrame,
        target_size: (u32, u32),
        vsync: bool,
    ) -> io::Result<PresentOutcome> {
        D3dPresenter::present_gpu_with_vsync(self, gpu, target_size, vsync)
            .map_err(io::Error::other)
    }

    fn present_with_vsync(
        &mut self,
        bytes: &[u8],
        source: (u32, u32),
        target_size: (u32, u32),
        vsync: bool,
    ) -> io::Result<PresentOutcome> {
        D3dPresenter::present_with_vsync(self, bytes, source, target_size, vsync)
            .map_err(io::Error::other)
    }
}

fn render_loop(shared: &RenderShared, presenter: &mut D3dPresenter) {
    render_loop_with(shared, presenter, SKIPPED_RETRY_INTERVAL);
}

fn render_loop_with(
    shared: &RenderShared,
    presenter: &mut impl PresentBackend,
    retry_interval: Duration,
) {
    let mut last_frame: Option<PendingFrame> = None;
    let mut retry_pending: Option<(u64, Instant)> = None;
    let mut probe_cooldown_until: Option<Instant> = None;
    let mut consecutive_skips: u32 = 0;
    const MAX_CONSECUTIVE_SKIP_RETRIES: u32 = 32;
    let mut state = shared.lock_state();
    loop {
        if state.stopped {
            break;
        }
        let next_frame = state.pending.take();
        let dirty = state.layout_dirty;
        let now = Instant::now();
        let retry_ready = retry_pending.is_some_and(|(_, due)| now >= due);
        if let Some(frame) = next_frame {
            last_frame = Some(frame);
            if consecutive_skips == 0 {
                retry_pending = None;
            }
        }
        let frame_to_draw = if dirty {
            retry_pending = None;
            probe_cooldown_until = None;
            consecutive_skips = 0;
            last_frame
                .as_ref()
                .map(|frame| (frame.clone(), state.request_seq))
        } else if consecutive_skips == 0 && retry_pending.is_none() {
            if state.request_seq > state.completed_seq {
                last_frame
                    .as_ref()
                    .map(|frame| (frame.clone(), state.request_seq))
            } else {
                None
            }
        } else if retry_ready {
            let seq = retry_pending
                .take()
                .map(|(seq, _)| seq)
                .unwrap_or(state.request_seq)
                .max(state.request_seq);
            last_frame.as_ref().map(|frame| (frame.clone(), seq))
        } else if retry_pending.is_none() && state.request_seq > state.completed_seq {
            // Previous static frame exhausted retries; probe recovery with capped backoff
            // instead of spinning at full arrival rate on every new frame (B463-01).
            if let Some(due) = probe_cooldown_until.filter(|due| now < *due) {
                retry_pending = Some((state.request_seq, due));
                None
            } else {
                last_frame
                    .as_ref()
                    .map(|frame| (frame.clone(), state.request_seq))
            }
        } else {
            None
        };
        let Some((frame, seq)) = frame_to_draw else {
            if let Some((_, due)) = retry_pending {
                let wait_for = due.saturating_duration_since(now);
                let (next_state, _) = shared
                    .wake
                    .wait_timeout(state, wait_for)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state = next_state;
            } else {
                state = shared
                    .wake
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            continue;
        };
        let painting = shared.painting.load(Ordering::Acquire);
        if !painting {
            state.layout_dirty = false;
            retry_pending = None;
            probe_cooldown_until = None;
            consecutive_skips = 0;
            state.completed_seq = state.completed_seq.max(seq);
            shared.done.notify_all();
            continue;
        }
        state.layout_dirty = false;
        let target_size = state.target_size;
        let draw_viewport = state.draw_viewport;
        let target_fps = state.target_fps;
        let vsync = state.vsync;
        let monitor_changed = std::mem::take(&mut state.monitor_changed);
        let on_presented = state.on_presented.clone();
        let on_failure = state.on_failure.clone();
        drop(state);

        presenter.set_target_fps(target_fps);
        presenter.set_draw_viewport(draw_viewport);
        if monitor_changed {
            presenter.configure_color_space();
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
                let presented =
                    dispatch_present_outcome(outcome, frame.serial, on_presented.as_ref());
                state = shared.lock_state();
                if presented {
                    retry_pending = None;
                    probe_cooldown_until = None;
                    consecutive_skips = 0;
                    state.completed_seq = state.completed_seq.max(seq);
                    shared.done.notify_all();
                } else if !state.layout_dirty {
                    consecutive_skips = consecutive_skips.saturating_add(1);
                    let shift = consecutive_skips.saturating_sub(1).min(4);
                    let backoff = retry_interval
                        .saturating_mul(1u32 << shift)
                        .min(Duration::from_millis(250));
                    if consecutive_skips <= MAX_CONSECUTIVE_SKIP_RETRIES {
                        retry_pending = Some((seq.max(state.request_seq), Instant::now() + backoff));
                    } else {
                        retry_pending = None;
                        probe_cooldown_until = Some(Instant::now() + backoff);
                        state.completed_seq = state.completed_seq.max(seq);
                        shared.done.notify_all();
                    }
                }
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
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "[stage=video_surface_dimensions] invalid surface rect {}x{} (left={} top={} right={} bottom={})",
                width, height, area.left, area.top, area.right, area.bottom
            ),
        ));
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

    struct MockPresenter {
        outcomes: std::collections::VecDeque<io::Result<PresentOutcome>>,
        attempts: Arc<Mutex<Vec<u8>>>,
        attempt_cv: Option<Arc<Condvar>>,
    }

    impl PresentBackend for MockPresenter {
        fn set_target_fps(&mut self, _fps: u16) {}
        fn set_draw_viewport(&mut self, _viewport: Option<(f32, f32, f32, f32)>) {}
        fn configure_color_space(&mut self) {}
        fn present_gpu_with_vsync(
            &mut self,
            _gpu: &GpuFrame,
            _target_size: (u32, u32),
            _vsync: bool,
        ) -> io::Result<PresentOutcome> {
            Ok(PresentOutcome::Skipped)
        }
        fn present_with_vsync(
            &mut self,
            bytes: &[u8],
            _source: (u32, u32),
            _target_size: (u32, u32),
            _vsync: bool,
        ) -> io::Result<PresentOutcome> {
            self.attempts
                .lock()
                .unwrap()
                .push(bytes.first().copied().unwrap_or(0));
            if let Some(cv) = &self.attempt_cv {
                cv.notify_all();
            }
            self.outcomes
                .pop_front()
                .unwrap_or(Ok(PresentOutcome::Presented(Duration::from_millis(1))))
        }
    }

    #[test]
    fn skipped_last_frame_is_retried_and_presented_without_firing_callback_on_skip() {
        let shared = Arc::new(RenderShared {
            state: Mutex::new(RenderState {
                pending: None,
                target_size: (128, 72),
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
        let presented_events = Arc::new(Mutex::new(Vec::new()));
        let cb_events = Arc::clone(&presented_events);
        let handle = VideoSurfaceHandle {
            shared: Arc::clone(&shared),
        };
        handle.set_callbacks(
            Arc::new(move |serial, dur| {
                cb_events.lock().unwrap().push((serial, dur));
            }),
            Arc::new(|| {}),
        );

        let attempts = Arc::new(Mutex::new(Vec::new()));
        let presenter_attempts = Arc::clone(&attempts);
        let worker_shared = Arc::clone(&shared);
        let dur = Duration::from_millis(2);
        let worker = thread::spawn(move || {
            let mut mock = MockPresenter {
                outcomes: std::collections::VecDeque::from([
                    Ok(PresentOutcome::Skipped),
                    Ok(PresentOutcome::Presented(dur)),
                ]),
                attempts: presenter_attempts,
                attempt_cv: None,
            };
            render_loop_with(&worker_shared, &mut mock, Duration::from_millis(5));
        });

        // Submit a single static/last frame (serial 7, marker byte 0x5A).
        handle.submit_frame(Arc::new(vec![0x5Au8; 16]), (128, 72), 7);

        // Wait for the skipped frame to be retried and presented.
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut state = shared.lock_state();
        while state.completed_seq < 1 {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .expect("timed out waiting for skipped frame retry to present");
            let (next, _) = shared.done.wait_timeout(state, remaining).unwrap();
            state = next;
        }
        state.stopped = true;
        shared.wake.notify_one();
        drop(state);
        worker.join().unwrap();

        // Presenter was invoked twice (initial Skipped + automatic retry Presented),
        // while on_presented callback fired only once (on Presented, never on Skipped).
        assert_eq!(*attempts.lock().unwrap(), vec![0x5Au8, 0x5Au8]);
        assert_eq!(*presented_events.lock().unwrap(), vec![(7, dur)]);
    }

    #[test]
    fn continuous_skips_across_new_frames_keep_backoff_and_recover() {
        let shared = Arc::new(RenderShared {
            state: Mutex::new(RenderState {
                pending: None,
                target_size: (128, 72),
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
        let presented_events = Arc::new(Mutex::new(Vec::new()));
        let cb_events = Arc::clone(&presented_events);
        let handle = VideoSurfaceHandle {
            shared: Arc::clone(&shared),
        };
        handle.set_callbacks(
            Arc::new(move |serial, dur| {
                cb_events.lock().unwrap().push((serial, dur));
            }),
            Arc::new(|| {}),
        );

        let attempts = Arc::new(Mutex::new(Vec::new()));
        let attempt_cv = Arc::new(Condvar::new());
        let presenter_attempts = Arc::clone(&attempts);
        let presenter_cv = Arc::clone(&attempt_cv);
        let worker_shared = Arc::clone(&shared);
        let dur = Duration::from_millis(1);
        let worker = thread::spawn(move || {
            let mut mock = MockPresenter {
                outcomes: std::collections::VecDeque::from([
                    Ok(PresentOutcome::Skipped),
                    Ok(PresentOutcome::Presented(dur)),
                ]),
                attempts: presenter_attempts,
                attempt_cv: Some(presenter_cv),
            };
            render_loop_with(&worker_shared, &mut mock, Duration::from_millis(25));
        });

        // First frame skips; wait deterministically until it enters MockPresenter before
        // submitting two more frames so CI scheduling jitter cannot reorder the test (B463-03).
        handle.submit_frame(Arc::new(vec![0x11u8; 16]), (128, 72), 1);
        {
            let deadline = Instant::now() + Duration::from_secs(1);
            let mut guard = attempts.lock().unwrap();
            while guard.is_empty() {
                let remaining = deadline
                    .checked_duration_since(Instant::now())
                    .expect("timed out waiting for first present attempt");
                let (next, _) = attempt_cv.wait_timeout(guard, remaining).unwrap();
                guard = next;
            }
        }
        handle.submit_frame(Arc::new(vec![0x22u8; 16]), (128, 72), 2);
        handle.submit_frame(Arc::new(vec![0x33u8; 16]), (128, 72), 3);

        let deadline = Instant::now() + Duration::from_secs(1);
        let mut state = shared.lock_state();
        while state.completed_seq < 3 {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .expect("timed out waiting for coalesced frame to present");
            let (next, _) = shared.done.wait_timeout(state, remaining).unwrap();
            state = next;
        }
        state.stopped = true;
        shared.wake.notify_one();
        drop(state);
        worker.join().unwrap();

        assert_eq!(*attempts.lock().unwrap(), vec![0x11u8, 0x33u8]);
        assert_eq!(*presented_events.lock().unwrap(), vec![(3, dur)]);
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
