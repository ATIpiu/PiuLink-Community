use super::{
    client_area,
    layout::{visible_video_rect, zoomed_video_rect},
    state::{Picture, PictureFormat, State},
    NEW_FRAME, TOAST_EXPIRE,
};
use crate::{chrome::Chrome, ipc::MicrophoneState};
use piulink_windows_player::{Packed444Format, PresentOutcome, VideoSurface};
use std::{
    ptr::null_mut,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
        EndPaint, IntersectClipRect, MonitorFromWindow, RestoreDC, SaveDC, SelectObject,
        SetStretchBltMode, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, COLORONCOLOR,
        DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, SRCCOPY,
    },
    UI::WindowsAndMessaging::{IsZoomed, KillTimer, PostMessageW, SetTimer},
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct ChromeLayout {
    client: [i32; 4],
    viewport: [i32; 4],
    target: Option<[i32; 4]>,
    overlays: [Option<[i32; 4]>; 4],
    fullscreen: bool,
    borderless_window: bool,
    zoom_percent: u16,
    display_revision: u64,
    toast_revision: Option<u64>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct GpuPresentKey {
    serial: u64,
    target: [i32; 4],
    zoomed: [i32; 4],
    overlays: [Option<[i32; 4]>; 4],
    monitor: isize,
}

fn rect_key(r: RECT) -> [i32; 4] {
    [r.left, r.top, r.right, r.bottom]
}

pub(super) struct PaintBuffer {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    width: i32,
    height: i32,
}

impl Default for PaintBuffer {
    fn default() -> Self {
        Self {
            dc: null_mut(),
            bitmap: null_mut(),
            previous: null_mut(),
            width: 0,
            height: 0,
        }
    }
}

impl PaintBuffer {
    unsafe fn acquire(&mut self, target_dc: HDC, width: i32, height: i32) -> HDC {
        if width <= 0 || height <= 0 {
            return target_dc;
        }
        if self.dc.is_null() || self.width != width || self.height != height {
            self.release();
            let mem_dc = CreateCompatibleDC(target_dc);
            if mem_dc.is_null() {
                return target_dc;
            }
            let bmp = CreateCompatibleBitmap(target_dc, width, height);
            if bmp.is_null() {
                DeleteDC(mem_dc);
                return target_dc;
            }
            let previous = SelectObject(mem_dc, bmp);
            self.dc = mem_dc;
            self.bitmap = bmp;
            self.previous = previous;
            self.width = width;
            self.height = height;
        }
        self.dc
    }

    pub(super) unsafe fn release(&mut self) {
        if !self.dc.is_null() {
            if !self.previous.is_null() {
                SelectObject(self.dc, self.previous);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            DeleteDC(self.dc);
            self.dc = null_mut();
            self.bitmap = null_mut();
            self.previous = null_mut();
            self.width = 0;
            self.height = 0;
        }
    }
}

impl Drop for PaintBuffer {
    fn drop(&mut self) {
        unsafe { self.release() };
    }
}

impl State {
    pub(super) unsafe fn arm_toast_expiry_timer(
        &self,
        window: HWND,
        revision: u64,
        remaining_ms: u64,
    ) {
        if self.armed_toast_revision.get() == Some(revision) {
            return;
        }
        let delay_ms = remaining_ms.saturating_add(16).clamp(16, u32::MAX as u64) as u32;
        if SetTimer(window, TOAST_EXPIRE, delay_ms, None) != 0 {
            self.armed_toast_revision.set(Some(revision));
        }
    }

    pub(super) fn reset_surface_retry(&self) {
        let mut retry = self.surface_retry.get();
        retry.reset();
        self.surface_retry.set(retry);
        self.last_gpu_present.set(None);
        self.surface_monitor.set(0);
    }

    pub(super) fn reset_surface_retry_if_failed(&self) {
        let retry = self.surface_retry.get();
        if retry.consecutive_failures > 0 || retry.cooldown_active {
            self.reset_surface_retry();
        }
    }

    pub(super) fn bind_gpu_surface(&self, window: HWND, surface: &VideoSurface) {
        let handle = surface.handle();
        handle.set_painting(self.controls.painting.load(Ordering::Acquire));
        let controls = Arc::clone(&self.controls);
        let hwnd = window as usize;
        handle.set_callbacks(
            Arc::new(move |_serial, elapsed| {
                record_present_outcome(
                    &controls.first_presented,
                    &controls.render_measurement,
                    PresentOutcome::Presented(elapsed),
                );
            }),
            Arc::new(move || unsafe {
                PostMessageW(hwnd as HWND, NEW_FRAME, 0, 0);
            }),
        );
        if let Ok(mut slot) = self.gpu_surface.lock() {
            *slot = Some(handle);
        }
    }

    pub(super) fn clear_gpu_surface(&self) {
        if let Ok(mut slot) = self.gpu_surface.lock() {
            *slot = None;
        }
        if let Ok(mut surface) = self.surface.try_borrow_mut() {
            surface.take();
        }
    }

    unsafe fn draw_surface(
        &self,
        window: HWND,
        picture: &Arc<Picture>,
        area: RECT,
        zoomed: RECT,
        overlays: [Option<RECT>; 4],
    ) -> bool {
        if area.right <= area.left || area.bottom <= area.top {
            return false;
        }
        let now = Instant::now();
        let mut retry = self.surface_retry.get();
        if !retry.can_attempt(now) {
            return false;
        }
        if retry.cooldown_active {
            retry.reset();
            self.surface_retry.set(retry);
        }
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) as isize;
        let key = GpuPresentKey {
            serial: picture.serial,
            target: rect_key(area),
            zoomed: rect_key(zoomed),
            overlays: overlays.map(|o| o.map(rect_key)),
            monitor,
        };
        if self.surface.borrow().is_some()
            && !self
                .surface
                .borrow()
                .as_ref()
                .is_some_and(|s| s.handle().is_failed())
            && self.last_gpu_present.get() == Some(key)
        {
            return true;
        }
        let Ok(mut surface) = self.surface.try_borrow_mut() else {
            return false;
        };
        let mut newly_created = false;
        if surface.is_none() {
            let color = picture.format.color(self.full_color_range);
            if let Ok(created) = VideoSurface::new(window, area, color) {
                self.bind_gpu_surface(window, &created);
                *surface = Some(created);
                newly_created = true;
            }
        }
        let draw_viewport = (rect_key(zoomed) != rect_key(area)).then(|| {
            (
                (zoomed.left - area.left) as f32,
                (zoomed.top - area.top) as f32,
                (zoomed.right - zoomed.left).max(1) as f32,
                (zoomed.bottom - zoomed.top).max(1) as f32,
            )
        });
        let moved = should_reconfigure_monitor(self.surface_monitor.replace(monitor), monitor);
        let succeeded = surface.as_mut().is_some_and(|surface| {
            let pending_frame = (newly_created || self.presented.get() != picture.serial).then(
                || {
                    let fallback =
                        Arc::clone(picture) as Arc<dyn piulink_windows_player::FrameBytes>;
                    (
                        picture.gpu_frame.clone(),
                        fallback,
                        (picture.width, picture.height),
                        picture.serial,
                    )
                },
            );
            surface
                .prepare_with_viewport(
                    area,
                    overlays,
                    draw_viewport,
                    self.enable_vsync,
                    moved,
                    pending_frame,
                )
                .is_ok()
        });
        if !succeeded {
            if let Ok(mut slot) = self.gpu_surface.lock() {
                *slot = None;
            }
            surface.take();
            self.last_gpu_present.set(None);
            retry.record_failure(now);
            self.surface_retry.set(retry);
        } else {
            retry.record_success();
            self.surface_retry.set(retry);
            self.last_gpu_present.set(Some(key));
        }
        succeeded
    }

    pub(super) unsafe fn present_new_frame_needs_paint(&self, window: HWND) -> bool {
        if !self.controls.painting.load(Ordering::Relaxed) {
            return false;
        }
        if !self.surface_retry.get().can_attempt(Instant::now()) {
            return true;
        }
        let Some(frame) = self.picture.lock().ok().and_then(|slot| slot.clone()) else {
            return false;
        };
        let rect = client_area(window);
        let chrome = self.chrome.borrow().clone();
        let fullscreen = self.windowed.get().is_some();
        let borderless_window = self.is_borderless_window();
        let frameless = fullscreen || borderless_window;
        let viewport = chrome
            .as_ref()
            .map_or(rect, |skin| skin.viewport(rect, frameless));
        let toolbar = chrome
            .as_ref()
            .filter(|_| frameless && self.show_toolbar.get())
            .map(|skin| skin.fullscreen_panel(viewport));
        let restore_handle = chrome
            .as_ref()
            .filter(|_| frameless && !self.show_toolbar.get())
            .map(|skin| skin.fullscreen_restore_handle(viewport));
        let hud_mode = self.controls.hud_mode_value();
        let stats_panel = hud_mode
            .is_visible()
            .then(|| chrome.as_ref()?.performance_panel(viewport, !hud_mode.should_log_detailed(), toolbar))
            .flatten();
        let mic_panel = self
            .controls
            .microphone
            .as_ref()
            .and_then(|status| status.lock().ok())
            .and_then(|status| match status.state {
                MicrophoneState::Starting | MicrophoneState::On | MicrophoneState::Stopping => {
                    chrome.as_ref().map(|skin| skin.microphone_panel(viewport))
                }
                _ => None,
            });
        let zoom_percent = self.zoom_percent.get();
        let zoomed = zoomed_video_rect(viewport, frame.width as i32, frame.height as i32, zoom_percent);
        let target = visible_video_rect(viewport, zoomed);
        if let (Some(skin), Some(panel)) = (chrome.as_ref(), stats_panel) {
            let mut pending_hud_log = None;
            if let Ok(info) = self.controls.performance.lock() {
                let mode = self.controls.hud_mode_value();
                let lines = if mode.should_log_detailed() {
                    pending_hud_log = Some(*info);
                    info.lines(frame.width, frame.height)
                } else {
                    info.simple_lines(frame.width, frame.height)
                };
                if let Ok(mut hud) = self.stats_hud.try_borrow_mut() {
                    let _ = hud.update(window, skin, panel, &lines);
                }
            }
            if let Some(info) = pending_hud_log {
                // File IO outside the performance lock: the lock is hot on the
                // bitrate-sampling path.
                self.controls.maybe_log_detailed_hud(info, frame.width, frame.height);
            }
        } else if let Ok(mut hud) = self.stats_hud.try_borrow_mut() {
            hud.hide();
        }
        let drop_hover_panel = self
            .drop_hover
            .get()
            .and_then(|_| chrome.as_ref()?.drop_hover_panel(viewport));
        let toast_info = drop_hover_panel
            .is_none()
            .then(|| {
                let snap = crate::stream_bar::peek_hot_apply_toast()?;
                let panel = chrome.as_ref()?.toast_panel(viewport)?;
                Some((snap.revision, panel))
            })
            .flatten();
        let toast_panel = toast_info.map(|(_, panel)| panel);
        let toast_revision = toast_info.map(|(rev, _)| rev);
        let guide_panel = chrome
            .as_ref()
            .filter(|_| {
                drop_hover_panel.is_none() && toast_panel.is_none() && self.show_guide.get()
            })
            .and_then(|skin| skin.guide_panel_avoiding_hud(viewport, fullscreen, toolbar, stats_panel));
        let overlays = [
            toolbar.or(restore_handle),
            None,
            mic_panel,
            select_bottom_overlay(drop_hover_panel, toast_panel, guide_panel),
        ];
        let layout = ChromeLayout {
            client: rect_key(rect),
            viewport: rect_key(viewport),
            target: Some(rect_key(target)),
            overlays: overlays.map(|o| o.map(rect_key)),
            fullscreen,
            borderless_window,
            zoom_percent,
            display_revision: crate::stream_bar::display_state_revision(),
            toast_revision,
        };
        drop(chrome);
        let on_gpu = self.draw_surface(window, &frame, target, zoomed, overlays);
        if !on_gpu {
            return true;
        }
        self.presented.set(frame.serial);
        self.last_chrome_layout.get() != Some(layout)
    }

    pub(super) unsafe fn paint(&self, window: HWND, print_dc: HDC) {
        let rect = client_area(window);
        let chrome = self.chrome.borrow().clone();
        let fullscreen = self.windowed.get().is_some();
        let borderless_window = self.is_borderless_window();
        let frameless = fullscreen || borderless_window;
        let viewport = chrome
            .as_ref()
            .map_or(rect, |skin| skin.viewport(rect, frameless));
        let frame = if self.playing.get() && self.failure.get().is_none() {
            self.picture.lock().ok().and_then(|slot| slot.clone())
        } else {
            None
        };
        let toolbar = chrome
            .as_ref()
            .filter(|_| frameless && self.show_toolbar.get())
            .map(|skin| skin.fullscreen_panel(viewport));
        let restore_handle = chrome
            .as_ref()
            .filter(|_| frameless && !self.show_toolbar.get())
            .map(|skin| skin.fullscreen_restore_handle(viewport));
        let stats = self
            .controls
            .hud_visible()
            .then(|| {
                let skin = chrome.as_ref()?;
                let frame = frame.as_ref()?;
                let info = *self.controls.performance.lock().ok()?;
                let mode = self.controls.hud_mode_value();
                let panel = skin.performance_panel(viewport, !mode.should_log_detailed(), toolbar)?;
                let lines = if mode.should_log_detailed() {
                    self.controls.maybe_log_detailed_hud(info, frame.width, frame.height);
                    info.lines(frame.width, frame.height)
                } else {
                    info.simple_lines(frame.width, frame.height)
                };
                Some((panel, lines))
            })
            .flatten();
        let microphone = self
            .controls
            .microphone
            .as_ref()
            .and_then(|status| status.lock().ok())
            .and_then(|status| match status.state {
                MicrophoneState::Starting => Some("正在开启麦克风"),
                MicrophoneState::On => Some("麦克风正在共享"),
                MicrophoneState::Stopping => Some("正在停止共享麦克风"),
                _ => None,
            });
        let microphone =
            microphone.zip(chrome.as_ref().map(|skin| skin.microphone_panel(viewport)));
        let zoom_percent = self.zoom_percent.get();
        let zoomed = frame.as_ref().map(|frame| {
            zoomed_video_rect(viewport, frame.width as i32, frame.height as i32, zoom_percent)
        });
        let target = zoomed.map(|z| visible_video_rect(viewport, z));
        let mut hud_rendered = false;
        if print_dc.is_null() {
            if let (Some(skin), Some((panel, lines))) = (chrome.as_deref(), stats.as_ref()) {
                if self.controls.painting.load(Ordering::Relaxed) {
                    if let Ok(mut hud) = self.stats_hud.try_borrow_mut() {
                        hud_rendered = hud.update(window, skin, *panel, lines);
                    }
                } else if let Ok(mut hud) = self.stats_hud.try_borrow_mut() {
                    hud.hide();
                }
            } else if let Ok(mut hud) = self.stats_hud.try_borrow_mut() {
                hud.hide();
            }
        }
        let drop_hover = self
            .drop_hover
            .get()
            .and_then(|hover| Some((hover, chrome.as_ref()?.drop_hover_panel(viewport)?)));
        let existing_toast = crate::stream_bar::peek_hot_apply_toast();
        let mut toast = if drop_hover.is_none() {
            existing_toast
                .as_ref()
                .and_then(|snap| Some((snap.clone(), chrome.as_ref()?.toast_panel(viewport)?)))
        } else {
            None
        };
        let guide_panel = chrome
            .as_ref()
            .filter(|_| drop_hover.is_none() && toast.is_none() && self.show_guide.get())
            .and_then(|skin| {
                skin.guide_panel_avoiding_hud(
                    viewport,
                    fullscreen,
                    toolbar,
                    stats.as_ref().map(|(panel, _)| *panel),
                )
            });
        let overlays = [
            toolbar.or(restore_handle),
            if hud_rendered {
                None
            } else {
                stats.as_ref().map(|(panel, _)| *panel)
            },
            microphone.map(|(_, rect)| rect),
            select_bottom_overlay(
                drop_hover.map(|(_, rect)| rect),
                toast.as_ref().map(|(_, rect)| *rect),
                guide_panel,
            ),
        ];
        let now = Instant::now();
        let presenting = print_dc.is_null() && self.controls.painting.load(Ordering::Relaxed);
        let on_gpu = match (frame.as_ref(), target, zoomed) {
            (Some(frame), Some(target), Some(zoomed)) if presenting => {
                self.draw_surface(window, frame, target, zoomed, overlays)
            }
            _ => false,
        };
        if presenting
            && !on_gpu
            && target.is_some_and(|area| area.right > area.left && area.bottom > area.top)
            && self.surface_retry.get().in_recovery_cooldown(Instant::now())
            && frame.as_ref().is_some_and(|frame| frame.format.hdr())
        {
            const HDR_RECOVERY_TOAST: &str =
                "显示器或 GPU 呈现暂时受限，正在退避冷却后自动重建渲染管线";
            let already_showing = existing_toast
                .as_ref()
                .is_some_and(|snap| snap.message == HDR_RECOVERY_TOAST);
            if !already_showing {
                crate::stream_bar::push_hot_apply_toast(HDR_RECOVERY_TOAST);
                if drop_hover.is_none() {
                    toast = crate::stream_bar::peek_hot_apply_toast()
                        .and_then(|snap| Some((snap, chrome.as_ref()?.toast_panel(viewport)?)));
                }
            }
        }
        let mut update = PAINTSTRUCT::default();
        let screen_dc = if print_dc.is_null() {
            BeginPaint(window, &mut update)
        } else {
            print_dc
        };
        if screen_dc.is_null() {
            return;
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let Ok(mut buffer) = self.paint_buffer.try_borrow_mut() else {
            if print_dc.is_null() {
                EndPaint(window, &update);
            }
            return;
        };
        let dc = buffer.acquire(screen_dc, width, height);
        if let Some(skin) = chrome.as_ref().filter(|_| !frameless) {
            skin.paint_title(
                dc,
                rect,
                self.hovered.get(),
                self.pressed.get(),
                IsZoomed(window) != 0,
                self.playing.get(),
            );
        }
        if let (Some(frame), Some(target), Some(zoomed)) = (frame, target, zoomed) {
            if !print_dc.is_null()
                || on_gpu
                || target.left != viewport.left
                || target.top != viewport.top
                || target.right != viewport.right
                || target.bottom != viewport.bottom
            {
                Chrome::paint_video_matte(dc, viewport);
            }
            let painted = on_gpu
                || (!frame.format.hdr()
                    && frame
                        .bitmap
                        .get_or_init(|| Bitmap::from_frame(&frame, self.full_color_range))
                        .as_ref()
                        .is_some_and(|bitmap| bitmap.draw_clipped(dc, zoomed, target)));
            if !on_gpu && presenting && painted && frame.serial != self.presented.replace(frame.serial) {
                self.controls.first_presented.store(true, Ordering::Release);
                if let Ok(mut render) = self.controls.render_measurement.lock() {
                    render.0 = render.0.saturating_add(1);
                    render.1 += now.elapsed();
                }
            }
            if let Some(skin) = chrome.as_ref() {
                if toolbar.is_some() {
                    skin.paint_floating_controls(
                        dc,
                        viewport,
                        self.hovered.get(),
                        borderless_window,
                    );
                } else if restore_handle.is_some() {
                    skin.paint_fullscreen_restore_handle(
                        dc,
                        viewport,
                        self.hovered.get() == crate::chrome::Button::ShowToolbar,
                    );
                }
                if !hud_rendered {
                    if let Some((panel, lines)) = stats {
                        skin.paint_performance(dc, panel, &lines);
                    }
                }
                if let Some((label, panel)) = microphone {
                    skin.paint_microphone(dc, panel, label);
                }
                let toast_visible_in_paint = toast.as_ref().is_some_and(|(_, panel)| {
                    !print_dc.is_null()
                        || (update.rcPaint.left < panel.right
                            && update.rcPaint.right > panel.left
                            && update.rcPaint.top < panel.bottom
                            && update.rcPaint.bottom > panel.top)
                });
                if let Some((hover, panel)) = drop_hover {
                    skin.paint_drop_hover(dc, panel, hover.file_count);
                } else if let Some((snap, panel)) = toast.as_ref() {
                    skin.paint_toast(dc, *panel, &snap.message);
                    if print_dc.is_null() && toast_visible_in_paint {
                        if let Some(mark) =
                            crate::stream_bar::mark_hot_apply_toast_displayed(snap.revision)
                        {
                            self.arm_toast_expiry_timer(window, snap.revision, mark.remaining_ms);
                        }
                    }
                } else if let Some(panel) = guide_panel {
                    skin.paint_guide(dc, panel, fullscreen, self.hovered.get());
                }
            }
            if print_dc.is_null() && toast.is_none() && self.armed_toast_revision.get().is_some() {
                if crate::stream_bar::peek_hot_apply_toast().is_none() {
                    KillTimer(window, TOAST_EXPIRE);
                    self.armed_toast_revision.set(None);
                }
            }
            if print_dc.is_null() {
                let recorded_toast_revision = toast.as_ref().and_then(|(snap, panel)| {
                    let intersects = update.rcPaint.left < panel.right
                        && update.rcPaint.right > panel.left
                        && update.rcPaint.top < panel.bottom
                        && update.rcPaint.bottom > panel.top;
                    if intersects {
                        Some(snap.revision)
                    } else {
                        self.last_chrome_layout
                            .get()
                            .and_then(|prev| prev.toast_revision)
                    }
                });
                self.last_chrome_layout.set(Some(ChromeLayout {
                    client: rect_key(rect),
                    viewport: rect_key(viewport),
                    target: Some(rect_key(target)),
                    overlays: overlays.map(|o| o.map(rect_key)),
                    fullscreen,
                    borderless_window,
                    zoom_percent,
                    display_revision: crate::stream_bar::display_state_revision(),
                    toast_revision: recorded_toast_revision,
                }));
            }
        } else {
            if let Some(skin) = chrome.as_ref() {
                skin.paint_wait(
                    dc,
                    viewport,
                    self.phase.get(),
                    self.failure.get(),
                    self.tick.get(),
                    self.hovered.get(),
                );
                if let Some((hover, panel)) = drop_hover {
                    skin.paint_drop_hover(dc, panel, hover.file_count);
                }
            }
            if print_dc.is_null() {
                self.last_chrome_layout.set(None);
            }
        }
        if dc != screen_dc {
            BitBlt(screen_dc, 0, 0, width, height, dc, 0, 0, SRCCOPY);
        }
        drop(buffer);
        if print_dc.is_null() {
            EndPaint(window, &update);
        }
    }
}

pub(super) struct Bitmap {
    width: i32,
    height: i32,
    pixels: Vec<u32>,
}

impl Bitmap {
    fn has_complete_pixels(&self) -> bool {
        usize::try_from(self.width)
            .ok()
            .and_then(|w| usize::try_from(self.height).ok().and_then(|h| w.checked_mul(h)))
            .is_some_and(|expected| expected > 0 && self.pixels.len() >= expected)
    }

    unsafe fn draw_clipped(&self, dc: HDC, rect: RECT, clip: RECT) -> bool {
        let saved = SaveDC(dc);
        if saved != 0 {
            IntersectClipRect(dc, clip.left, clip.top, clip.right, clip.bottom);
        }
        let ok = self.draw(dc, rect);
        if saved != 0 {
            RestoreDC(dc, saved);
        }
        ok
    }

    unsafe fn draw(&self, dc: HDC, rect: RECT) -> bool {
        if !self.has_complete_pixels() {
            return false;
        }
        let bitmap = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: self.width,
                biHeight: -self.height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        SetStretchBltMode(dc, COLORONCOLOR);
        StretchDIBits(
            dc,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            0,
            0,
            self.width,
            self.height,
            self.pixels.as_ptr().cast(),
            &bitmap,
            DIB_RGB_COLORS,
            SRCCOPY,
        ) > 0
    }

    fn from_frame(frame: &Picture, full_range: bool) -> Option<Self> {
        if frame.format.hdr() {
            return None;
        }
        let width = frame.width as usize;
        let height = frame.height as usize;
        let total_pixels = width.checked_mul(height)?;
        if total_pixels == 0 {
            return None;
        }
        let mut pixels = Vec::with_capacity(total_pixels);
        let (offset, gain, red, green_cb, green_cr, blue) = if full_range {
            (0, 256, 403, 48, 120, 475)
        } else {
            (16, 298, 459, 55, 136, 541)
        };
        let convert = |y: u8, u: u8, v: u8| {
            let cb = i32::from(u) - 128;
            let cr = i32::from(v) - 128;
            let luma = gain * (i32::from(y) - offset).max(0);
            let clamp = |value: i32| ((value + 128) >> 8).clamp(0, 255) as u32;
            let r = clamp(luma + red * cr);
            let g = clamp(luma - green_cb * cb - green_cr * cr);
            let b = clamp(luma + blue * cb);
            b | g << 8 | r << 16
        };
        match frame.format {
            PictureFormat::Nv12 => {
                let y_len = width.checked_mul(height)?;
                if frame.bytes.len() >= y_len {
                    let (y, uv) = frame.bytes.split_at(y_len);
                    let chroma_rows = if width > 0 { uv.len() / width } else { 0 };
                    if chroma_rows > 0 {
                        for (row, luma) in y.chunks_exact(width).enumerate() {
                            let chroma_row = (row / 2).min(chroma_rows - 1);
                            let chroma = &uv[chroma_row * width..(chroma_row + 1) * width];
                            for (pair, uv) in luma.chunks_exact(2).zip(chroma.chunks_exact(2)) {
                                pixels.extend(pair.iter().map(|&y| convert(y, uv[0], uv[1])));
                            }
                        }
                    }
                }
            }
            PictureFormat::Chroma444(Packed444Format::Ayuv) => {
                pixels.extend(
                    frame
                        .bytes
                        .chunks_exact(4)
                        .map(|ayuv| convert(ayuv[2], ayuv[1], ayuv[0])),
                );
            }
            PictureFormat::P010 | PictureFormat::Chroma444(Packed444Format::Y410) => {
                return None;
            }
        }
        Some(Self {
            width: frame.width as i32,
            height: frame.height as i32,
            pixels,
        })
    }
}

fn select_bottom_overlay(
    drop_hover: Option<RECT>,
    toast: Option<RECT>,
    guide: Option<RECT>,
) -> Option<RECT> {
    drop_hover.or(toast).or(guide)
}

fn record_present_outcome(
    first_presented: &AtomicBool,
    render_measurement: &Mutex<(u32, Duration)>,
    outcome: PresentOutcome,
) {
    if let PresentOutcome::Presented(elapsed) = outcome {
        first_presented.store(true, Ordering::Release);
        if let Ok(mut render) = render_measurement.lock() {
            render.0 = render.0.saturating_add(1);
            render.1 += elapsed;
        }
    }
}

fn should_reconfigure_monitor(previous_monitor: isize, current_monitor: isize) -> bool {
    previous_monitor != current_monitor
}

const GPU_SURFACE_MAX_RETRIES: u32 = 5;
const GPU_SURFACE_RETRY_BACKOFF: Duration = Duration::from_millis(250);
const GPU_SURFACE_RECOVERY_COOLDOWN: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct SurfaceRetryState {
    pub(super) consecutive_failures: u32,
    retry_after: Option<Instant>,
    pub(super) cooldown_active: bool,
}

impl SurfaceRetryState {
    fn can_attempt(&self, now: Instant) -> bool {
        self.retry_after.is_none_or(|until| now >= until)
    }

    fn in_recovery_cooldown(&self, now: Instant) -> bool {
        self.cooldown_active && !self.can_attempt(now)
    }

    fn record_success(&mut self) {
        self.consecutive_failures = 0;
        self.retry_after = None;
        self.cooldown_active = false;
    }

    fn record_failure(&mut self, now: Instant) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures >= GPU_SURFACE_MAX_RETRIES {
            self.cooldown_active = true;
            self.retry_after = Some(now + GPU_SURFACE_RECOVERY_COOLDOWN);
        } else {
            self.retry_after = Some(now + GPU_SURFACE_RETRY_BACKOFF);
        }
    }

    fn reset(&mut self) {
        self.consecutive_failures = 0;
        self.retry_after = None;
        self.cooldown_active = false;
    }
}

#[cfg(test)]
mod render_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn gpu_surface_retry_backs_off_without_permanent_latch_and_resets_on_display_change() {
        let mut retry = SurfaceRetryState::default();
        let t0 = Instant::now();
        assert!(retry.can_attempt(t0));
        assert!(!retry.in_recovery_cooldown(t0));

        // Single GPU TDR / display-switch failure enters backoff without latching permanently.
        retry.record_failure(t0);
        assert!(!retry.in_recovery_cooldown(t0));
        assert!(!retry.can_attempt(t0 + Duration::from_millis(100)));
        assert!(retry.can_attempt(t0 + GPU_SURFACE_RETRY_BACKOFF));

        // Success clears failure count.
        retry.record_success();
        assert_eq!(retry.consecutive_failures, 0);
        assert!(!retry.in_recovery_cooldown(t0));

        // Exhausting bounded retries enters a timed cooldown instead of latching permanently.
        let mut now = t0;
        for _ in 0..GPU_SURFACE_MAX_RETRIES {
            retry.record_failure(now);
            now += GPU_SURFACE_RETRY_BACKOFF;
        }
        let cooldown_start = now - GPU_SURFACE_RETRY_BACKOFF;
        assert!(retry.in_recovery_cooldown(cooldown_start + Duration::from_secs(1)));
        assert!(!retry.can_attempt(cooldown_start + Duration::from_secs(1)));
        // After cooldown elapses, retry is automatically allowed again (lockscreen/sleep recovery).
        assert!(retry.can_attempt(cooldown_start + GPU_SURFACE_RECOVERY_COOLDOWN));

        retry.reset();
        assert!(!retry.in_recovery_cooldown(now));
        assert!(retry.can_attempt(now));
    }

    #[test]
    fn display_change_monitor_reset_reconfigures_same_monitor() {
        let monitor_handle: isize = 0x10001;
        let surface_monitor = Cell::new(monitor_handle);

        // Steady state on the same monitor does not reconfigure.
        assert!(!should_reconfigure_monitor(
            surface_monitor.replace(monitor_handle),
            monitor_handle
        ));

        // Resetting surface_monitor to 0 on WM_DISPLAYCHANGE (e.g. Win+Alt+B HDR toggle)
        // forces reconfigure on the next draw_surface() even on the same HMONITOR.
        surface_monitor.set(0);
        assert!(should_reconfigure_monitor(
            surface_monitor.replace(monitor_handle),
            monitor_handle
        ));
        assert!(!should_reconfigure_monitor(
            surface_monitor.replace(monitor_handle),
            monitor_handle
        ));
    }

    #[test]
    fn gdi_bitmap_fallback_rejects_empty_zero_copy_picture_without_oob_draw() {
        let zero_copy_picture = Picture {
            width: 1920,
            height: 1080,
            bytes: Vec::new(),
            gpu_frame: None,
            serial: 1,
            format: PictureFormat::Nv12,
            bitmap: std::sync::OnceLock::new(),
        };
        let bitmap = Bitmap::from_frame(&zero_copy_picture, false);
        assert!(bitmap.as_ref().is_none_or(|b| !b.has_complete_pixels()));

        let hdr_picture = Picture {
            width: 1920,
            height: 1080,
            bytes: Vec::new(),
            gpu_frame: None,
            serial: 2,
            format: PictureFormat::P010,
            bitmap: std::sync::OnceLock::new(),
        };
        assert!(Bitmap::from_frame(&hdr_picture, false).is_none());
    }

    #[test]
    fn skipped_present_outcome_does_not_advance_first_presented_or_render_stats() {
        let first_presented = AtomicBool::new(false);
        let render_measurement = Mutex::new((0u32, Duration::ZERO));

        record_present_outcome(&first_presented, &render_measurement, PresentOutcome::Skipped);
        assert!(!first_presented.load(Ordering::Acquire));
        assert_eq!(*render_measurement.lock().unwrap(), (0, Duration::ZERO));

        let blit = Duration::from_millis(2);
        record_present_outcome(
            &first_presented,
            &render_measurement,
            PresentOutcome::Presented(blit),
        );
        assert!(first_presented.load(Ordering::Acquire));
        assert_eq!(*render_measurement.lock().unwrap(), (1, blit));

        // Subsequent Skipped must not increment rendered counters or alter accumulated time.
        record_present_outcome(&first_presented, &render_measurement, PresentOutcome::Skipped);
        assert_eq!(*render_measurement.lock().unwrap(), (1, blit));
    }

    #[test]
    fn toast_takes_priority_over_onboarding_guide_while_drop_hover_stays_topmost() {
        let drop_rect = RECT {
            left: 10,
            top: 10,
            right: 200,
            bottom: 50,
        };
        let toast_rect = RECT {
            left: 20,
            top: 600,
            right: 380,
            bottom: 634,
        };
        let guide_rect = RECT {
            left: 30,
            top: 60,
            right: 570,
            bottom: 96,
        };

        // During onboarding guide, an active toast must be selected over the guide.
        assert_eq!(
            select_bottom_overlay(None, Some(toast_rect), Some(guide_rect)).map(rect_key),
            Some(rect_key(toast_rect))
        );
        // Once the toast expires, onboarding guide resumes.
        assert_eq!(
            select_bottom_overlay(None, None, Some(guide_rect)).map(rect_key),
            Some(rect_key(guide_rect))
        );
        // Active file drag hover stays topmost above both toast and guide.
        assert_eq!(
            select_bottom_overlay(Some(drop_rect), Some(toast_rect), Some(guide_rect))
                .map(rect_key),
            Some(rect_key(drop_rect))
        );
    }
}
