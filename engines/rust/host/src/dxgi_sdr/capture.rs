use super::cursor::{Cursor, Shape};
use super::wgc;
use super::windows_timer::Timer;
use anyhow::{ensure, Context, Result};
use std::{
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{IUnknown, Interface},
    Win32::Graphics::{
        Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
        Direct3D11::*,
        Dxgi::{Common::*, *},
        Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO},
    },
};
use windows_sys::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

#[path = "capture_wake.rs"]
mod capture_wake;

pub(super) fn initial_cursor_visibility() -> bool {
    std::env::var("PIULINK_CAPTURE_CURSOR").as_deref() != Ok("0")
}

pub(super) fn cursor_command(line: &str) -> Option<bool> {
    match line {
        "cursor 0" => Some(false),
        "cursor 1" => Some(true),
        _ => None,
    }
}

pub(super) struct DpiContext(DPI_AWARENESS_CONTEXT);

impl DpiContext {
    pub(super) fn per_monitor() -> Self {
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

pub(super) fn monitor_rect(monitor: HMONITOR) -> Result<windows::Win32::Foundation::RECT> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    ensure!(
        unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool(),
        "capture monitor disappeared"
    );
    Ok(info.rcMonitor)
}

impl Drop for DpiContext {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

pub struct Desktop {
    duplication: IDXGIOutputDuplication,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    held: bool,
    size: (u32, u32),
    format: DXGI_FORMAT,
    rotation: u32,
    hdr: bool,
    desktop: Option<ID3D11Texture2D>,
    cursor: Option<Cursor>,
    cursor_visible: bool,
    cursor_changed: bool,
    position: Option<[i32; 2]>,
    protected_notice: Option<Instant>,
}

impl Desktop {
    pub fn open(
        adapter: &IDXGIAdapter1,
        output: &IDXGIOutput,
        scrgb: bool,
        hdr: bool,
    ) -> Result<Self> {
        // DuplicateOutput1 can reject a high-density output from a DPI-unaware thread.
        let _dpi = DpiContext::per_monitor();
        let mut device = None;
        unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
        }
        let device = device.context("missing Desktop Duplication D3D11 device")?;
        super::scheduling::tune(adapter, &device);
        let context = unsafe { device.GetImmediateContext()? };
        let unknown: IUnknown = device.cast()?;
        let format = if scrgb {
            DXGI_FORMAT_R16G16B16A16_FLOAT
        } else {
            DXGI_FORMAT_B8G8R8A8_UNORM
        };
        let output5 = output.cast::<IDXGIOutput5>();
        let create = || match &output5 {
            Ok(output) => unsafe { output.DuplicateOutput1(&unknown, 0, &[format]) },
            Err(error) if !scrgb && error.code() == windows::Win32::Foundation::E_NOINTERFACE => {
                let output: IDXGIOutput1 = output.cast()?;
                unsafe { output.DuplicateOutput(&unknown) }
            }
            Err(error) => Err(error.clone()),
        };
        let duplication = match create() {
            Ok(active) => active,
            Err(_) => {
                thread::sleep(Duration::from_millis(200));
                create().context("opening DXGI desktop duplication")?
            }
        };
        let dup = unsafe { duplication.GetDesc() };
        let output = unsafe { output.GetDesc()? };
        let rotation = output.Rotation.0.saturating_sub(1) as u32;
        // The DXGI output can cache logical coordinates from the factory's DPI context.
        let monitor = monitor_rect(output.Monitor)?;
        let (width, height) = (monitor.right - monitor.left, monitor.bottom - monitor.top);
        ensure!(
            rotation < 4 && width > 0 && height > 0 && output.Rotation == dup.Rotation,
            "Desktop Duplication output changed"
        );
        let size = if rotation & 1 == 0 {
            (width as u32, height as u32)
        } else {
            (height as u32, width as u32)
        };
        Ok(Self {
            duplication,
            device,
            context,
            held: false,
            size,
            format,
            rotation,
            hdr,
            desktop: None,
            cursor: None,
            cursor_visible: true,
            cursor_changed: false,
            position: None,
            protected_notice: None,
        })
    }

    // The duplicated surface becomes invalid on release. Keep a clean local copy
    // for hardware-pointer updates that arrive without a new desktop presentation.
    pub fn next_before(&mut self, deadline: Instant) -> Result<Option<ID3D11Texture2D>> {
        loop {
            self.release()?;
            if std::mem::take(&mut self.cursor_changed) {
                if let Some(surface) = self.render_cached()? {
                    return Ok(Some(surface));
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let timeout = remaining.as_millis().min(u32::MAX as u128) as u32;
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            match unsafe {
                self.duplication
                    .AcquireNextFrame(timeout, &mut info, &mut resource)
            } {
                Ok(()) => self.held = true,
                Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                Err(err) => return Err(err).context("acquiring DXGI desktop frame"),
            }
            if info.ProtectedContentMaskedOut.as_bool()
                && self
                    .protected_notice
                    .is_none_or(|notice| notice.elapsed() >= Duration::from_secs(10))
            {
                eprintln!("Windows masked protected content in Desktop Duplication");
                self.protected_notice = Some(Instant::now());
            }
            let presented = info.LastPresentTime != 0;
            let pointer_moved = info.LastMouseUpdateTime != 0;
            if pointer_moved {
                self.position = info.PointerPosition.Visible.as_bool().then_some([
                    info.PointerPosition.Position.x,
                    info.PointerPosition.Position.y,
                ]);
            }
            if info.PointerShapeBufferSize != 0 {
                let shape = self.pointer_shape(info.PointerShapeBufferSize)?;
                let cursor = match &mut self.cursor {
                    Some(cursor) => cursor,
                    None => self
                        .cursor
                        .insert(Cursor::new(&self.device, self.rotation, self.hdr)?),
                };
                cursor.set_shape(&self.device, shape)?;
            }
            if presented {
                let texture: ID3D11Texture2D =
                    resource.context("missing DXGI desktop surface")?.cast()?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                unsafe { texture.GetDesc(&mut desc) };
                ensure!(
                    (desc.Width, desc.Height) == self.size
                        && desc.Format == self.format
                        && desc.ArraySize == 1
                        && desc.MipLevels == 1,
                    "Desktop Duplication texture changed: expected {:?} {:?}, got {}x{} {:?} (array {}, mip {})",
                    self.size, self.format, desc.Width, desc.Height, desc.Format, desc.ArraySize, desc.MipLevels
                );
                let cached = match &self.desktop {
                    Some(cached) => cached,
                    None => self.desktop.insert(super::gpu::texture(
                        &self.device,
                        &D3D11_TEXTURE2D_DESC {
                            Usage: D3D11_USAGE_DEFAULT,
                            CPUAccessFlags: 0,
                            BindFlags: 0,
                            MiscFlags: 0,
                            ..desc
                        },
                    )?),
                };
                unsafe { self.context.CopyResource(cached, &texture) };
            }
            if presented || pointer_moved || info.PointerShapeBufferSize != 0 {
                if let Some(surface) = self.render_cached()? {
                    return Ok(Some(surface));
                }
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
        }
    }

    fn render_cached(&mut self) -> Result<Option<ID3D11Texture2D>> {
        let Some(desktop) = &self.desktop else {
            return Ok(None);
        };
        let surface = match (self.cursor_visible, self.position, &mut self.cursor) {
            (true, Some(position), Some(cursor)) => cursor.composite(
                &self.device, &self.context, desktop, position, self.size, self.format,
            )?,
            _ => desktop.clone(),
        };
        Ok(Some(surface))
    }

    fn pointer_shape(&self, bytes: u32) -> Result<Shape> {
        ensure!(bytes <= 16 * 1024 * 1024, "DXGI pointer shape too large");
        let mut data = vec![0; bytes as usize];
        let mut size = 0;
        let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        unsafe {
            self.duplication.GetFramePointerShape(
                bytes,
                data.as_mut_ptr().cast(),
                &mut size,
                &mut info,
            )?;
        }
        Shape::decode(
            data.get(..size as usize)
                .context("truncated DXGI pointer shape")?,
            &info,
        )
    }

    fn release(&mut self) -> Result<()> {
        if std::mem::take(&mut self.held) {
            let status = unsafe { self.duplication.ReleaseFrame() };
            if !matches!(&status, Err(err) if err.code() == DXGI_ERROR_INVALID_CALL) {
                status.context("releasing DXGI desktop frame")?;
            }
        }
        Ok(())
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

pub(super) enum Source {
    Graphics(wgc::Capture),
    Duplication(Desktop),
}

impl Source {
    pub(super) fn first_frame(&mut self, monitor: HMONITOR) -> Result<DesktopFrame> {
        let wake = std::env::var("PIULINK_CAPTURE_WAKE").as_deref() == Ok("1");
        capture_wake::first(
            Instant::now(), wake, |deadline| self.next_before(deadline),
            || {
                if capture_wake::wake_cursor(monitor) {
                    eprintln!("Desktop capture requested an initial cursor wake");
                }
            },
        )?.context("capture did not deliver the initial desktop frame")
    }

    pub(super) fn set_cursor_visible(&mut self, visible: bool) {
        match self {
            Self::Graphics(capture) => {
                if let Err(error) = capture.set_cursor_visible(visible) {
                    eprintln!("WGC cursor visibility unavailable: {error}");
                }
            }
            Self::Duplication(capture) => {
                capture.cursor_changed |= capture.cursor_visible != visible;
                capture.cursor_visible = visible;
            }
        }
    }

    pub(super) fn next_for_encode(&mut self, deadline: Instant, timer: &Timer) -> Result<Option<DesktopFrame>> {
        let deadline = if matches!(self, Self::Duplication(_)) {
            // DXGI's blocking millisecond wait can overrun an entire frame
            // period. Take a nonblocking sample with time left for conversion.
            timer.wait_until(deadline - Duration::from_millis(2))?;
            Instant::now()
        } else {
            deadline
        };
        self.next_before(deadline)
    }

    pub(super) fn next_before(&mut self, deadline: Instant) -> Result<Option<DesktopFrame>> {
        match self {
            Self::Graphics(capture) => {
                Ok(capture.next_before(deadline)?.map(DesktopFrame::Graphics))
            }
            Self::Duplication(capture) => Ok(capture
                .next_before(deadline)?
                .map(DesktopFrame::Duplication)),
        }
    }
}

pub(super) enum DesktopFrame {
    Graphics(wgc::Frame),
    Duplication(ID3D11Texture2D),
}

impl DesktopFrame {
    pub(super) fn texture(&self) -> Result<(ID3D11Texture2D, u32)> {
        match self {
            Self::Graphics(frame) => Ok((frame.texture()?, 0)),
            Self::Duplication(texture) => Ok((texture.clone(), 0)),
        }
    }
}
