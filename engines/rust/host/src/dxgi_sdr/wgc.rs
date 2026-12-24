use crate::windows_timer::Timer;
use anyhow::{ensure, Context, Result};
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Instant,
};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::{
    core::{factory, Error, IInspectable, Interface},
    Foundation::{TimeSpan, TypedEventHandler},
    Graphics::{
        Capture::{
            Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
            GraphicsCaptureSession,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::{
                D3D11CreateDevice, ID3D11Multithread, ID3D11Texture2D,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                D3D11_SDK_VERSION,
            },
            Dxgi::{IDXGIAdapter1, IDXGIDevice},
            Gdi::HMONITOR,
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
            RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED,
        },
    },
};

const BUFFERS: i32 = 2;

pub struct Apartment;

impl Apartment {
    pub fn initialize() -> Result<Self> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() }
    }
}

pub struct Frame(Direct3D11CaptureFrame);

impl Frame {
    pub fn texture(&self) -> Result<ID3D11Texture2D> {
        let surface: IDirect3DDxgiInterfaceAccess = self.0.Surface()?.cast()?;
        Ok(unsafe { surface.GetInterface()? })
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

pub struct Capture {
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    item: GraphicsCaptureItem,
    winrt_device: IDirect3DDevice,
    pixel_format: DirectXPixelFormat,
    arrived: Option<i64>,
    closed: Option<i64>,
    ended: Arc<AtomicBool>,
    ready: Arc<OwnedHandle>,
    deadline: Timer,
    size: SizeInt32,
    pending_encoder_resize: Option<(u32, u32)>,
    last_recreate: Option<Instant>,
}

impl Capture {
    pub fn cursor_visible(&self) -> Result<bool> {
        Ok(self.session.IsCursorCaptureEnabled()?)
    }

    pub fn set_cursor_visible(&self, visible: bool) -> Result<()> {
        if self.cursor_visible()? != visible {
            self.session.SetIsCursorCaptureEnabled(visible)?;
        }
        Ok(())
    }

    pub fn open(adapter: &IDXGIAdapter1, monitor: HMONITOR, linear: bool, cursor_visible: bool) -> Result<Self> {
        Self::open_with_interval(adapter, monitor, linear, cursor_visible, None)
    }

    pub fn open_with_interval(
        adapter: &IDXGIAdapter1,
        monitor: HMONITOR,
        linear: bool,
        cursor_visible: bool,
        min_update_interval: Option<std::time::Duration>,
    ) -> Result<Self> {
        ensure!(GraphicsCaptureSession::IsSupported()?, "WGC unavailable");
        let mut device = None;
        unsafe {
            if D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
            .is_err()
            {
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
        }
        let device = device.context("missing WGC D3D11 device")?;
        super::scheduling::tune(adapter, &device);
        let lock: ID3D11Multithread = device.cast()?;
        unsafe {
            let _ = lock.SetMultithreadProtected(true);
        }
        let dxgi: IDXGIDevice = device.cast()?;
        let winrt: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let mut item = None;
        let mut last_err = None;
        for attempt in 0..6 {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(60));
            }
            match unsafe { interop.CreateForMonitor(monitor) } {
                Ok(created) => {
                    item = Some(created);
                    break;
                }
                Err(err) => last_err = Some(err),
            }
        }
        let item: GraphicsCaptureItem = match item {
            Some(created) => created,
            None => return Err(last_err.unwrap().into()),
        };
        let size = item.Size()?;
        ensure!(size.Width > 0 && size.Height > 0, "WGC output is empty");
        let format = if linear {
            DirectXPixelFormat::R16G16B16A16Float
        } else {
            DirectXPixelFormat::B8G8R8A8UIntNormalized
        };
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&winrt, format, BUFFERS, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        let event = unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error()).context("creating WGC frame event");
        }
        let ready = Arc::new(unsafe { OwnedHandle::from_raw_handle(event) });
        let ended = Arc::new(AtomicBool::new(false));
        let mut capture = Self {
            session,
            pool,
            item,
            winrt_device: winrt,
            pixel_format: format,
            arrived: None,
            closed: None,
            ended: ended.clone(),
            ready,
            deadline: Timer::open().context("creating WGC deadline timer")?,
            size,
            pending_encoder_resize: None,
            last_recreate: None,
        };
        let wake_frame = capture.ready.clone();
        capture.arrived = Some(capture.pool.FrameArrived(&TypedEventHandler::<
            Direct3D11CaptureFramePool,
            IInspectable,
        >::new(move |_, _| {
            unsafe { SetEvent(wake_frame.as_raw_handle()) };
            Ok(())
        }))?);
        let wake_closed = capture.ready.clone();
        capture.closed = Some(capture.item.Closed(&TypedEventHandler::<
            GraphicsCaptureItem,
            IInspectable,
        >::new(move |_, _| {
            ended.store(true, Ordering::Release);
            unsafe { SetEvent(wake_closed.as_raw_handle()) };
            Ok(())
        }))?);
        // These properties are version- and policy-dependent on Windows.
        let _ = capture.session.SetIsBorderRequired(false);
        let min_update = TimeSpan {
            Duration: min_update_ticks(min_update_interval),
        };
        let _ = capture.session.SetMinUpdateInterval(min_update);
        if let Err(error) = capture.set_cursor_visible(cursor_visible) {
            eprintln!("WGC cursor visibility unavailable: {error}");
        }
        capture.session.StartCapture()?;
        Ok(capture)
    }

    pub fn take_pending_resize(&mut self) -> Option<(u32, u32)> {
        self.pending_encoder_resize.take()
    }

    pub fn restore_pending_resize(&mut self, size: (u32, u32)) {
        if self.pending_encoder_resize.is_none() {
            self.pending_encoder_resize = Some(size);
        }
    }

    #[allow(dead_code)]
    pub fn content_size(&self) -> (u32, u32) {
        (self.size.Width.max(0) as u32, self.size.Height.max(0) as u32)
    }

    pub fn next_before(&mut self, deadline: Instant) -> Result<Option<Frame>> {
        loop {
            ensure!(!self.ended.load(Ordering::Acquire), "WGC output closed");
            let mut latest = None;
            for _ in 0..BUFFERS {
                match self.pool.TryGetNextFrame() {
                    Ok(frame) => latest = Some(Frame(frame)),
                    // windows-rs maps a successful null frame to its empty error.
                    Err(err) if err.code() == Error::empty().code() => break,
                    Err(err) => return Err(err.into()),
                }
            }
            if let Some(frame) = latest {
                const MIN_RECREATE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(150);
                let content_size = frame.0.ContentSize()?;
                if !(2..=16_384).contains(&content_size.Width)
                    || !(2..=16_384).contains(&content_size.Height)
                {
                    continue;
                }
                if content_size != self.size {
                    if self
                        .last_recreate
                        .is_some_and(|at| at.elapsed() < MIN_RECREATE_INTERVAL)
                    {
                        continue;
                    }
                    self.size = content_size;
                    self.last_recreate = Some(Instant::now());
                    self.pool.Recreate(
                        &self.winrt_device,
                        self.pixel_format,
                        BUFFERS,
                        content_size,
                    )?;
                    self.pending_encoder_resize =
                        Some((content_size.Width as u32, content_size.Height as u32));
                    continue;
                }
                return Ok(Some(frame));
            }
            if !self.deadline.event_before(&self.ready, deadline)? {
                return Ok(None);
            }
        }
    }
}

fn min_update_ticks(interval: Option<std::time::Duration>) -> i64 {
    match interval {
        Some(duration) => (duration.as_nanos() / 100).clamp(1, i64::MAX as u128) as i64,
        None => 1,
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(token) = self.closed {
            let _ = self.item.RemoveClosed(token);
        }
        if let Some(token) = self.arrived {
            let _ = self.pool.RemoveFrameArrived(token);
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

#[cfg(test)]
mod tests {
    use super::min_update_ticks;
    use std::time::Duration;

    #[test]
    fn wgc_min_update_interval_maps_duration_to_100ns_ticks() {
        assert_eq!(min_update_ticks(None), 1);
        assert_eq!(min_update_ticks(Some(Duration::ZERO)), 1);
        assert_eq!(min_update_ticks(Some(Duration::from_micros(4_857))), 48_570);
        assert_eq!(min_update_ticks(Some(Duration::from_millis(14))), 140_000);
    }
}
