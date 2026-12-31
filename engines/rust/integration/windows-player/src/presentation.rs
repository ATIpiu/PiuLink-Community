use crate::d3d_video::{
    check_and_clear_device_lost, clear_shared_device_if, hardware_device_with_lock,
    set_preferred_monitor_for_window, GpuFrame,
};
use std::{
    ptr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows::{
    core::{s, Error, Interface, Result, HRESULT, PCSTR},
    Win32::{
        Foundation::{CloseHandle, E_INVALIDARG, E_UNEXPECTED, HANDLE, HWND},
        Graphics::{
            Direct3D::{
                Fxc::D3DCompile, ID3DBlob, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
                D3D_SRV_DIMENSION_TEXTURE2D,
            },
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
};

const DEFAULT_FRAME_LATENCY_TIMEOUT_MS: u32 = 16;
const DXGI_STATUS_OCCLUDED_HR: HRESULT = HRESULT(0x087A_0001u32 as i32);

pub(crate) fn frame_latency_timeout_ms_for_fps(fps: u16) -> u32 {
    if fps == 0 {
        return DEFAULT_FRAME_LATENCY_TIMEOUT_MS;
    }
    let period_ms = 1000u32 / u32::from(fps);
    period_ms.clamp(4, 34)
}

fn format_dxgi_present_result(hr: HRESULT, blit_duration: Duration) -> Result<PresentOutcome> {
    if hr == DXGI_STATUS_OCCLUDED_HR || hr == DXGI_ERROR_WAS_STILL_DRAWING {
        Ok(PresentOutcome::Skipped)
    } else {
        hr.ok()?;
        Ok(PresentOutcome::Presented(blit_duration))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PresentOutcome {
    Presented(Duration),
    Skipped,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoColor {
    Bt709Limited,
    Bt709Full,
    Hdr10,
    Bt709Limited444,
    Bt709Full444,
    Hdr10444,
}

impl VideoColor {
    fn format(
        self,
    ) -> (
        DXGI_FORMAT,
        DXGI_COLOR_SPACE_TYPE,
        DXGI_FORMAT,
        DXGI_COLOR_SPACE_TYPE,
    ) {
        match self {
            Self::Bt709Limited | Self::Bt709Limited444 => (
                if self.packed_444() {
                    DXGI_FORMAT_AYUV
                } else {
                    DXGI_FORMAT_NV12
                },
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            ),
            Self::Bt709Full | Self::Bt709Full444 => (
                if self.packed_444() {
                    DXGI_FORMAT_AYUV
                } else {
                    DXGI_FORMAT_NV12
                },
                DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            ),
            Self::Hdr10 | Self::Hdr10444 => (
                if self.packed_444() {
                    DXGI_FORMAT_Y410
                } else {
                    DXGI_FORMAT_P010
                },
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020,
                DXGI_FORMAT_R10G10B10A2_UNORM,
                DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
            ),
        }
    }

    fn bytes_per_sample(self) -> u32 {
        if self.packed_444() {
            4
        } else if self.hdr() {
            2
        } else {
            1
        }
    }

    fn packed_444(self) -> bool {
        matches!(
            self,
            Self::Bt709Limited444 | Self::Bt709Full444 | Self::Hdr10444
        )
    }

    fn hdr(self) -> bool {
        matches!(self, Self::Hdr10 | Self::Hdr10444)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Hdr10Metadata {
    pub red_primary: [u16; 2],
    pub green_primary: [u16; 2],
    pub blue_primary: [u16; 2],
    pub white_point: [u16; 2],
    pub max_mastering_luminance: u32,
    pub min_mastering_luminance: u32,
    pub max_content_light_level: u16,
    pub max_frame_average_light_level: u16,
}

impl Hdr10Metadata {
    /// Parse the 27-byte `0x010e` HDR_STATUS payload (1-byte enabled flag + 13 little-endian u16 fields).
    pub fn from_hdr_status_payload(payload: &[u8]) -> Option<Self> {
        if payload.len() < 27 || payload[0] == 0 {
            return None;
        }
        let mut fields = [0u16; 13];
        for (dst, chunk) in fields.iter_mut().zip(payload[1..27].chunks_exact(2)) {
            *dst = u16::from_le_bytes([chunk[0], chunk[1]]);
        }
        if fields.iter().all(|&value| value == 0) {
            return None;
        }
        let max_fall = if fields[11] != 0 {
            fields[11]
        } else {
            fields[12]
        };
        Some(Self {
            red_primary: [fields[0], fields[1]],
            green_primary: [fields[2], fields[3]],
            blue_primary: [fields[4], fields[5]],
            white_point: [fields[6], fields[7]],
            max_mastering_luminance: u32::from(fields[8]),
            min_mastering_luminance: u32::from(fields[9]),
            max_content_light_level: fields[10],
            max_frame_average_light_level: max_fall,
        })
    }

    fn to_dxgi(self) -> DXGI_HDR_METADATA_HDR10 {
        DXGI_HDR_METADATA_HDR10 {
            RedPrimary: self.red_primary,
            GreenPrimary: self.green_primary,
            BluePrimary: self.blue_primary,
            WhitePoint: self.white_point,
            MaxMasteringLuminance: self.max_mastering_luminance,
            MinMasteringLuminance: self.min_mastering_luminance,
            MaxContentLightLevel: self.max_content_light_level,
            MaxFrameAverageLightLevel: self.max_frame_average_light_level,
        }
    }
}

static ACTIVE_HDR10_METADATA: Mutex<Option<Hdr10Metadata>> = Mutex::new(None);

pub fn set_active_hdr10_metadata(metadata: Option<Hdr10Metadata>) {
    let mut slot = ACTIVE_HDR10_METADATA
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *slot = metadata;
}

fn active_hdr10_metadata() -> Option<Hdr10Metadata> {
    *ACTIVE_HDR10_METADATA
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn check_color_space_support_result(hdr: bool, result: Result<u32>) -> Result<()> {
    match result {
        Ok(support)
            if support & DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT.0 as u32 == 0 =>
        {
            Err(Error::from(DXGI_ERROR_UNSUPPORTED))
        }
        Ok(_) => Ok(()),
        Err(err) if !hdr && err.code() == DXGI_ERROR_NOT_CURRENTLY_AVAILABLE => Ok(()),
        Err(err) => Err(err),
    }
}

fn set_color_space_result(hdr: bool, result: Result<()>) -> Result<()> {
    match result {
        Ok(()) => Ok(()),
        Err(err) if !hdr && err.code() == DXGI_ERROR_NOT_CURRENTLY_AVAILABLE => Ok(()),
        Err(err) => Err(err),
    }
}

pub struct D3dPresenter {
    window: HWND,
    color: VideoColor,
    hdr_tonemap_sdr: bool,
    frame_latency_timeout_ms: u32,
    draw_viewport: Option<(f32, f32, f32, f32)>,
    inner: Option<PresenterInner>,
    applied_hdr_metadata: Option<Hdr10Metadata>,
}

struct PresenterInner {
    chain: IDXGISwapChain3,
    renderer: VideoProcessor,
    size: (u32, u32),
    allow_tearing: bool,
    frame_latency_waitable: HANDLE,
}

impl Drop for PresenterInner {
    fn drop(&mut self) {
        if !self.frame_latency_waitable.is_invalid() && !self.frame_latency_waitable.0.is_null() {
            unsafe {
                let closed = CloseHandle(self.frame_latency_waitable);
                debug_assert!(
                    closed.is_ok(),
                    "CloseHandle on frame_latency_waitable failed: {closed:?}"
                );
            }
        }
    }
}

pub(crate) fn swap_chain_flags(allow_tearing: bool) -> DXGI_SWAP_CHAIN_FLAG {
    let mut flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0;
    if allow_tearing {
        flags |= DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0;
    }
    DXGI_SWAP_CHAIN_FLAG(flags)
}

pub(crate) fn present_sync_and_flags(vsync: bool, allow_tearing: bool) -> (u32, DXGI_PRESENT) {
    if vsync {
        (1, DXGI_PRESENT(0))
    } else if allow_tearing {
        (0, DXGI_PRESENT_ALLOW_TEARING)
    } else {
        (0, DXGI_PRESENT(0))
    }
}

const MIN_VSYNC_FRAME_LATENCY_WAIT_MS: u32 = 50;
const MAX_VSYNC_FRAME_LATENCY_WAIT_MS: u32 = 100;

/// Wait budget for `GetFrameLatencyWaitableObject()` before touching the shared
/// D3D11 immediate context.
/// - With VSync enabled, `present_*` runs on the dedicated present worker thread
///   outside any D3D11 lock. Wait long enough to cover a full display VBlank
///   (e.g. 59.94Hz = 16.683ms, 30Hz = 33.33ms, 24Hz = 41.7ms) even when the
///   stream FPS exceeds the monitor refresh rate (e.g. 90fps/144fps on 59.94Hz).
/// - With VSync disabled, poll non-blockingly (`0 ms`) so low-latency tearing
///   presents never stall behind display scanout.
pub(crate) fn frame_latency_wait_ms(vsync: bool, fps_timeout_ms: u32) -> u32 {
    if vsync {
        fps_timeout_ms
            .saturating_add(2)
            .clamp(MIN_VSYNC_FRAME_LATENCY_WAIT_MS, MAX_VSYNC_FRAME_LATENCY_WAIT_MS)
    } else {
        0
    }
}

/// Decide whether to skip presenting after waiting on the swap-chain frame
/// latency waitable object.
/// With VSync enabled, only proceed when `WaitForSingleObjectEx` returned
/// `WAIT_OBJECT_0`; on `WAIT_TIMEOUT` (or any wait failure) skip `Present(1, 0)`
/// so we never block into a full flip queue while holding D3D11/DXGI internal
/// device locks shared with the hardware video decoder.
pub(crate) fn should_skip_present_after_latency_wait(vsync: bool, wait_status: u32) -> bool {
    vsync && wait_status != windows_sys::Win32::Foundation::WAIT_OBJECT_0
}

impl D3dPresenter {
    /// Create a flip-model swap chain for a dedicated video viewport.
    ///
    /// # Safety
    /// `window` must remain a valid HWND until the presenter is dropped. Do not
    /// paint GDI or attach another swap chain to the video viewport while in use.
    pub unsafe fn new(window: HWND, size: (u32, u32), color: VideoColor) -> Result<Self> {
        validate_size(size)?;
        if window.0.is_null() {
            return Err(Error::from(E_INVALIDARG));
        }
        let inner = PresenterInner::new(window, size, color, false)?;
        let mut presenter = Self {
            window,
            color,
            hdr_tonemap_sdr: false,
            frame_latency_timeout_ms: DEFAULT_FRAME_LATENCY_TIMEOUT_MS,
            draw_viewport: None,
            inner: Some(inner),
            applied_hdr_metadata: None,
        };
        presenter.configure_color_space_strict()?;
        presenter.sync_hdr_metadata();
        Ok(presenter)
    }

    pub fn set_target_fps(&mut self, fps: u16) {
        self.frame_latency_timeout_ms = frame_latency_timeout_ms_for_fps(fps);
    }

    pub fn set_draw_viewport(&mut self, viewport: Option<(f32, f32, f32, f32)>) {
        self.draw_viewport = viewport;
    }

    /// Display packed two-plane NV12 for SDR or packed P010 for HDR10.
    pub fn present(&mut self, data: &[u8], source: (u32, u32), target: (u32, u32)) -> Result<()> {
        self.present_with_vsync(data, source, target, true).map(|_| ())
    }

    /// Present a decoded GPU-resident NV12/P010 texture directly without CPU readback or upload.
    pub fn present_gpu_with_vsync(
        &mut self,
        frame: &GpuFrame,
        target: (u32, u32),
        vsync: bool,
    ) -> Result<PresentOutcome> {
        validate_size(target)?;
        if self.inner.is_none() {
            unsafe {
                self.inner = Some(PresenterInner::new(
                    self.window,
                    target,
                    self.color,
                    self.hdr_tonemap_sdr,
                )?);
            }
            self.applied_hdr_metadata = None;
            self.configure_color_space()?;
        }
        self.sync_hdr_metadata();
        match self.present_gpu_inner(frame, target, vsync) {
            Ok(outcome) => Ok(outcome),
            Err(err) if is_device_lost(err.code()) => {
                if let Some(old) = self.inner.take() {
                    clear_shared_device_if(&old.renderer.device);
                }
                unsafe {
                    self.inner = Some(PresenterInner::new(
                        self.window,
                        target,
                        self.color,
                        self.hdr_tonemap_sdr,
                    )?);
                }
                self.applied_hdr_metadata = None;
                self.configure_color_space()?;
                self.sync_hdr_metadata();
                match self.present_gpu_inner(frame, target, vsync) {
                    Ok(outcome) => Ok(outcome),
                    Err(retry_err)
                        if retry_err.code() == DXGI_ERROR_UNSUPPORTED
                            || is_device_lost(retry_err.code()) =>
                    {
                        Ok(PresentOutcome::Skipped)
                    }
                    Err(retry_err) => Err(retry_err),
                }
            }
            Err(err) => Err(err),
        }
    }

    fn present_gpu_inner(
        &mut self,
        frame: &GpuFrame,
        target: (u32, u32),
        vsync: bool,
    ) -> Result<PresentOutcome> {
        validate_size((frame.width, frame.height))?;
        let needs_color_space = {
            let inner = self
                .inner
                .as_mut()
                .ok_or_else(|| Error::from(E_UNEXPECTED))?;
            if frame.device_raw() != inner.renderer.device.as_raw() as usize {
                check_and_clear_device_lost(&inner.renderer.device, DXGI_ERROR_UNSUPPORTED);
                return Err(Error::from(DXGI_ERROR_UNSUPPORTED));
            }
            if !video_color_matches_gpu_format(inner.renderer.color, frame.format()) {
                return Err(Error::from(DXGI_ERROR_UNSUPPORTED));
            }
            unsafe {
                if target != inner.size {
                    inner.renderer.clear_rtv_cache();
                    match inner.chain.ResizeBuffers(
                        0,
                        target.0,
                        target.1,
                        DXGI_FORMAT_UNKNOWN,
                        swap_chain_flags(inner.allow_tearing),
                    ) {
                        Ok(()) => {
                            inner.size = target;
                            true
                        }
                        Err(err) if err.code() == DXGI_ERROR_INVALID_CALL => {
                            return Ok(PresentOutcome::Skipped);
                        }
                        Err(err) => return Err(err),
                    }
                } else {
                    false
                }
            }
        };
        if needs_color_space {
            self.configure_color_space()?;
        }
        let latency_timeout = self.frame_latency_timeout_ms;
        let draw_viewport = self.draw_viewport;
        let inner = self
            .inner
            .as_mut()
            .ok_or_else(|| Error::from(E_UNEXPECTED))?;
        unsafe {
            if !inner.frame_latency_waitable.is_invalid()
                && !inner.frame_latency_waitable.0.is_null()
            {
                let wait_ms = frame_latency_wait_ms(vsync, latency_timeout);
                let wait_status = windows_sys::Win32::System::Threading::WaitForSingleObjectEx(
                    inner.frame_latency_waitable.0,
                    wait_ms,
                    0,
                );
                if should_skip_present_after_latency_wait(vsync, wait_status) {
                    return Ok(PresentOutcome::Skipped);
                }
            }
            let (sync_interval, present_flags) = present_sync_and_flags(vsync, inner.allow_tearing);
            let blit_started = Instant::now();
            {
                let back_buffer: ID3D11Texture2D = inner.chain.GetBuffer(0)?;
                inner
                    .renderer
                    .blit_gpu(frame, target, draw_viewport, &back_buffer)?;
            }
            let blit_duration = blit_started.elapsed();
            let present_hr = inner.chain.Present(sync_interval, present_flags);
            format_dxgi_present_result(present_hr, blit_duration)
        }
    }

    /// Upload and blit the frame, then present. Returns `PresentOutcome::Presented`
    /// with the duration spent on texture upload and shader blit ONLY (excluding
    /// `IDXGISwapChain::Present` VSync wait) so `render_ms` telemetry reflects GPU
    /// blit cost rather than display refresh pacing, or `PresentOutcome::Skipped`
    /// when presentation was skipped due to a transient swap-chain resize refusal
    /// or `DXGI_STATUS_OCCLUDED`.
    pub fn present_with_vsync(
        &mut self,
        data: &[u8],
        source: (u32, u32),
        target: (u32, u32),
        vsync: bool,
    ) -> Result<PresentOutcome> {
        validate_size(target)?;
        if self.inner.is_none() {
            unsafe {
                self.inner = Some(PresenterInner::new(
                    self.window,
                    target,
                    self.color,
                    self.hdr_tonemap_sdr,
                )?);
            }
            self.applied_hdr_metadata = None;
            self.configure_color_space()?;
        }
        self.sync_hdr_metadata();
        match self.present_inner(data, source, target, vsync) {
            Ok(outcome) => Ok(outcome),
            Err(err) if is_device_lost(err.code()) => {
                if let Some(old) = self.inner.take() {
                    clear_shared_device_if(&old.renderer.device);
                }
                unsafe {
                    self.inner = Some(PresenterInner::new(
                        self.window,
                        target,
                        self.color,
                        self.hdr_tonemap_sdr,
                    )?);
                }
                self.applied_hdr_metadata = None;
                self.configure_color_space()?;
                self.sync_hdr_metadata();
                self.present_inner(data, source, target, vsync)
            }
            Err(err) => Err(err),
        }
    }

    fn present_inner(
        &mut self,
        data: &[u8],
        source: (u32, u32),
        target: (u32, u32),
        vsync: bool,
    ) -> Result<PresentOutcome> {
        let needs_color_space = {
            let inner = self
                .inner
                .as_mut()
                .ok_or_else(|| Error::from(E_UNEXPECTED))?;
            unsafe {
                if target != inner.size {
                    inner.renderer.clear_rtv_cache();
                    match inner.chain.ResizeBuffers(
                        0,
                        target.0,
                        target.1,
                        DXGI_FORMAT_UNKNOWN,
                        swap_chain_flags(inner.allow_tearing),
                    ) {
                        Ok(()) => {
                            inner.size = target;
                            true
                        }
                        Err(err) if err.code() == DXGI_ERROR_INVALID_CALL => {
                            return Ok(PresentOutcome::Skipped);
                        }
                        Err(err) => return Err(err),
                    }
                } else {
                    false
                }
            }
        };
        if needs_color_space {
            self.configure_color_space()?;
        }
        let latency_timeout = self.frame_latency_timeout_ms;
        let draw_viewport = self.draw_viewport;
        let inner = self
            .inner
            .as_mut()
            .ok_or_else(|| Error::from(E_UNEXPECTED))?;
        unsafe {
            if !inner.frame_latency_waitable.is_invalid()
                && !inner.frame_latency_waitable.0.is_null()
            {
                let wait_ms = frame_latency_wait_ms(vsync, latency_timeout);
                let wait_status = windows_sys::Win32::System::Threading::WaitForSingleObjectEx(
                    inner.frame_latency_waitable.0,
                    wait_ms,
                    0,
                );
                if should_skip_present_after_latency_wait(vsync, wait_status) {
                    return Ok(PresentOutcome::Skipped);
                }
            }
            let (sync_interval, present_flags) = present_sync_and_flags(vsync, inner.allow_tearing);
            let blit_started = Instant::now();
            {
                let back_buffer: ID3D11Texture2D = inner.chain.GetBuffer(0)?;
                inner
                    .renderer
                    .blit(data, source, target, draw_viewport, &back_buffer)?;
            }
            let blit_duration = blit_started.elapsed();
            let present_hr = inner.chain.Present(sync_interval, present_flags);
            format_dxgi_present_result(present_hr, blit_duration)
        }
    }

    fn configure_color_space_strict(&self) -> Result<()> {
        let Some(inner) = self.inner.as_ref() else {
            return Err(Error::from(E_UNEXPECTED));
        };
        let hdr = inner.renderer.color.hdr() && !self.hdr_tonemap_sdr;
        let space = if self.hdr_tonemap_sdr {
            DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
        } else {
            inner.renderer.color.format().3
        };
        unsafe {
            check_color_space_support_result(hdr, inner.chain.CheckColorSpaceSupport(space))?;
            set_color_space_result(hdr, inner.chain.SetColorSpace1(space))?;
            if hdr {
                if let Some(meta) = active_hdr10_metadata() {
                    apply_swapchain_hdr10_metadata(&inner.chain, meta);
                }
            }
            Ok(())
        }
    }

    /// Recheck after the viewport changes monitors or Windows toggles HDR.
    /// When an HDR stream moves to an SDR display (or Windows HDR is turned off),
    /// transparently downgrade to an SDR swap chain with ST.2084->BT.709 tone mapping.
    pub fn configure_color_space(&mut self) -> Result<()> {
        if !self.color.hdr() {
            return self.configure_color_space_strict();
        }
        let target = self
            .inner
            .as_ref()
            .map(|i| i.size)
            .ok_or_else(|| Error::from(E_UNEXPECTED))?;
        if self.hdr_tonemap_sdr {
            // Probe whether HDR became available again (e.g. moved back to an HDR monitor).
            let mut probe_sdr_only = false;
            if let Some(inner) = self.inner.as_ref() {
                let hdr_space = self.color.format().3;
                let can_hdr = unsafe {
                    check_color_space_support_result(
                        true,
                        inner.chain.CheckColorSpaceSupport(hdr_space),
                    )
                    .is_ok()
                };
                if can_hdr {
                    self.inner = None;
                    unsafe {
                        if let Ok(rebuilt) =
                            PresenterInner::new(self.window, target, self.color, false)
                        {
                            self.inner = Some(rebuilt);
                            self.hdr_tonemap_sdr = false;
                            if self.configure_color_space_strict().is_ok() {
                                self.applied_hdr_metadata = None;
                                self.sync_hdr_metadata();
                                return Ok(());
                            }
                        }
                    }
                    probe_sdr_only = true;
                }
            }
            if probe_sdr_only || self.inner.is_none() {
                self.inner = None;
                self.hdr_tonemap_sdr = true;
                unsafe {
                    self.inner =
                        Some(PresenterInner::new(self.window, target, self.color, true)?);
                }
            }
            return self.configure_color_space_strict();
        }

        match self.configure_color_space_strict() {
            Ok(()) => Ok(()),
            Err(err)
                if matches!(
                    err.code(),
                    DXGI_ERROR_UNSUPPORTED | DXGI_ERROR_NOT_CURRENTLY_AVAILABLE
                ) =>
            {
                eprintln!(
                    "[piulink-windows-player] HDR color space unavailable on current monitor; enabling SDR tone-mapping swap chain"
                );
                self.inner = None;
                self.hdr_tonemap_sdr = true;
                unsafe {
                    self.inner =
                        Some(PresenterInner::new(self.window, target, self.color, true)?);
                }
                self.applied_hdr_metadata = None;
                self.configure_color_space_strict()
            }
            Err(err) => Err(err),
        }
    }

    fn sync_hdr_metadata(&mut self) {
        if !self.color.hdr() || self.hdr_tonemap_sdr {
            return;
        }
        let Some(meta) = active_hdr10_metadata() else {
            return;
        };
        if self.applied_hdr_metadata == Some(meta) {
            return;
        }
        if let Some(inner) = self.inner.as_ref() {
            unsafe {
                apply_swapchain_hdr10_metadata(&inner.chain, meta);
            }
            self.applied_hdr_metadata = Some(meta);
        }
    }
}

unsafe fn apply_swapchain_hdr10_metadata(chain: &IDXGISwapChain3, metadata: Hdr10Metadata) {
    let Ok(chain4) = chain.cast::<IDXGISwapChain4>() else {
        return;
    };
    let dxgi_meta = metadata.to_dxgi();
    let bytes = std::slice::from_raw_parts(
        (&dxgi_meta as *const DXGI_HDR_METADATA_HDR10).cast::<u8>(),
        std::mem::size_of::<DXGI_HDR_METADATA_HDR10>(),
    );
    let _ = chain4.SetHDRMetaData(DXGI_HDR_METADATA_TYPE_HDR10, Some(bytes));
}

impl PresenterInner {
    unsafe fn new(
        window: HWND,
        size: (u32, u32),
        color: VideoColor,
        hdr_tonemap_sdr: bool,
    ) -> Result<Self> {
        set_preferred_monitor_for_window(window);
        let renderer = VideoProcessor::new_with_tonemap(color, hdr_tonemap_sdr)?;
        if let Ok(dxgi_device1) = renderer.device.cast::<IDXGIDevice1>() {
            let _ = dxgi_device1.SetMaximumFrameLatency(1);
        }
        let adapter = renderer.device.cast::<IDXGIDevice>()?.GetAdapter()?;
        let factory: IDXGIFactory2 = adapter.GetParent()?;
        let mut tearing_flag = windows::core::BOOL(0);
        let allow_tearing = factory
            .cast::<IDXGIFactory5>()
            .and_then(|factory5| {
                factory5.CheckFeatureSupport(
                    DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                    (&mut tearing_flag as *mut windows::core::BOOL).cast(),
                    std::mem::size_of_val(&tearing_flag) as u32,
                )
            })
            .is_ok()
            && tearing_flag.as_bool();
        let format = if hdr_tonemap_sdr {
            DXGI_FORMAT_B8G8R8A8_UNORM
        } else {
            color.format().2
        };
        let chain: IDXGISwapChain3 = factory
            .CreateSwapChainForHwnd(
                &renderer.device,
                window,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: size.0,
                    Height: size.1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 3,
                    Scaling: DXGI_SCALING_STRETCH,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                    AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                    Flags: swap_chain_flags(allow_tearing).0 as u32,
                    ..Default::default()
                },
                None,
                None::<&IDXGIOutput>,
            )?
            .cast()?;
        factory.MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER)?;
        let _ = chain.SetMaximumFrameLatency(1);
        let frame_latency_waitable = chain.GetFrameLatencyWaitableObject();
        Ok(Self {
            chain,
            renderer,
            size,
            allow_tearing,
            frame_latency_waitable,
        })
    }
}

fn is_device_lost(hr: windows::core::HRESULT) -> bool {
    matches!(
        hr,
        DXGI_ERROR_DEVICE_REMOVED
            | DXGI_ERROR_DEVICE_RESET
            | DXGI_ERROR_DEVICE_HUNG
            | DXGI_ERROR_DRIVER_INTERNAL_ERROR
    )
}

const PRESENT_SHADER: &[u8] = br#"
Texture2D<float4> tex_y : register(t0);
Texture2D<float4> tex_uv : register(t1);
SamplerState linear_clamp : register(s0);

struct VsOut {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

VsOut vs_main(uint id : SV_VertexID) {
    VsOut o;
    float2 pos = float2((id << 1) & 2, id & 2);
    o.uv = pos;
    o.pos = float4(pos.x * 2.0 - 1.0, 1.0 - pos.y * 2.0, 0.0, 1.0);
    return o;
}

float4 bt709_to_rgb(float y, float u, float v) {
    float r = y + 1.5748 * v;
    float g = y - 0.1873242729 * u - 0.4681242729 * v;
    float b = y + 1.8556 * u;
    return float4(saturate(float3(r, g, b)), 1.0);
}

float4 bt2020_to_rgb(float y, float u, float v) {
    float r = y + 1.4746 * v;
    float g = y - 0.1645531268 * u - 0.5713531268 * v;
    float b = y + 1.8814 * u;
    return float4(saturate(float3(r, g, b)), 1.0);
}

float4 ps_nv12_limited(VsOut i) : SV_Target {
    float y = (tex_y.Sample(linear_clamp, i.uv).r * 255.0 - 16.0) / 219.0;
    float2 uv = (tex_uv.Sample(linear_clamp, i.uv).rg * 255.0 - 128.0) / 224.0;
    return bt709_to_rgb(y, uv.x, uv.y);
}

float4 ps_nv12_full(VsOut i) : SV_Target {
    float y = tex_y.Sample(linear_clamp, i.uv).r;
    float2 uv = tex_uv.Sample(linear_clamp, i.uv).rg - (128.0 / 255.0);
    return bt709_to_rgb(y, uv.x, uv.y);
}

float4 ps_p010(VsOut i) : SV_Target {
    float scale = 65535.0 / 64.0;
    float y = (tex_y.Sample(linear_clamp, i.uv).r * scale - 64.0) / 876.0;
    float2 uv = (tex_uv.Sample(linear_clamp, i.uv).rg * scale - 512.0) / 896.0;
    return bt2020_to_rgb(y, uv.x, uv.y);
}

float4 ps_ayuv_limited(VsOut i) : SV_Target {
    float4 p = tex_y.Sample(linear_clamp, i.uv);
    float y = (p.b * 255.0 - 16.0) / 219.0;
    float u = (p.g * 255.0 - 128.0) / 224.0;
    float v = (p.r * 255.0 - 128.0) / 224.0;
    return bt709_to_rgb(y, u, v);
}

float4 ps_ayuv_full(VsOut i) : SV_Target {
    float4 p = tex_y.Sample(linear_clamp, i.uv);
    float y = p.b;
    float u = p.g - (128.0 / 255.0);
    float v = p.r - (128.0 / 255.0);
    return bt709_to_rgb(y, u, v);
}

float4 ps_y410(VsOut i) : SV_Target {
    float4 p = tex_y.Sample(linear_clamp, i.uv);
    float y = (p.g * 1023.0 - 64.0) / 876.0;
    float u = (p.r * 1023.0 - 512.0) / 896.0;
    float v = (p.b * 1023.0 - 512.0) / 896.0;
    return bt2020_to_rgb(y, u, v);
}

float4 ps_rgba(VsOut i) : SV_Target {
    return float4(tex_y.Sample(linear_clamp, i.uv).rgb, 1.0);
}

float3 pq_to_linear(float3 pq) {
    float3 p = pow(max(pq, 0.0), 1.0 / 78.840625);
    float3 num = max(p - 0.8359375, 0.0);
    float3 den = max(18.8515625 - 18.6875 * p, 1e-5);
    return pow(num / den, 1.0 / 0.1593017578125) * 100.0;
}

float3 bt2020_linear_to_bt709_sdr(float3 rgb2020) {
    float3 rgb709 = float3(
        dot(rgb2020, float3(1.6605, -0.5876, -0.0728)),
        dot(rgb2020, float3(-0.1246, 1.1329, -0.0083)),
        dot(rgb2020, float3(-0.0182, -0.1006, 1.1187))
    );
    rgb709 = max(rgb709, 0.0);
    float3 mapped = rgb709 / (1.0 + rgb709);
    return saturate(pow(mapped, 1.0 / 2.2));
}

float4 ps_p010_tonemap_sdr(VsOut i) : SV_Target {
    float3 pq = ps_p010(i).rgb;
    return float4(bt2020_linear_to_bt709_sdr(pq_to_linear(pq)), 1.0);
}

float4 ps_y410_tonemap_sdr(VsOut i) : SV_Target {
    float3 pq = ps_y410(i).rgb;
    return float4(bt2020_linear_to_bt709_sdr(pq_to_linear(pq)), 1.0);
}
"#;

unsafe fn compile_shader(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    let mut blob = None;
    let mut errors = None;
    if let Err(err) = D3DCompile(
        PRESENT_SHADER.as_ptr().cast(),
        PRESENT_SHADER.len(),
        PCSTR::null(),
        None,
        None,
        entry,
        target,
        0,
        0,
        &mut blob,
        Some(&mut errors),
    ) {
        if let Some(errors) = errors {
            let msg = std::slice::from_raw_parts(
                errors.GetBufferPointer().cast::<u8>(),
                errors.GetBufferSize(),
            );
            eprintln!("D3DCompile error: {}", String::from_utf8_lossy(msg));
        }
        return Err(err);
    }
    blob.ok_or_else(|| Error::from(E_UNEXPECTED))
}

unsafe fn shader_bytes(blob: &ID3DBlob) -> &[u8] {
    std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize())
}

struct GpuSrvEntry {
    texture_raw: usize,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    _texture: ID3D11Texture2D,
    y_srv: ID3D11ShaderResourceView,
    uv_srv: Option<ID3D11ShaderResourceView>,
}

fn video_color_matches_gpu_format(color: VideoColor, format: DXGI_FORMAT) -> bool {
    if matches!(
        color,
        VideoColor::Bt709Limited444 | VideoColor::Bt709Full444
    ) && format == DXGI_FORMAT_B8G8R8A8_UNORM
    {
        return true;
    }
    !color.packed_444() && color.format().0 == format
}

struct VideoProcessor {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    context_lock: Option<Arc<Mutex<()>>>,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    ps_rgba: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    color: VideoColor,
    inputs: Option<InputTextures>,
    gpu_srvs: Vec<GpuSrvEntry>,
    cached_rtv: Option<(usize, ID3D11RenderTargetView)>,
}

struct InputTextures {
    y: ID3D11Texture2D,
    y_srv: ID3D11ShaderResourceView,
    uv: Option<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
    source: (u32, u32),
}

impl VideoProcessor {
    #[allow(dead_code)]
    unsafe fn new(color: VideoColor) -> Result<Self> {
        Self::new_with_tonemap(color, false)
    }

    unsafe fn new_with_tonemap(color: VideoColor, hdr_tonemap_sdr: bool) -> Result<Self> {
        let (device, context, context_lock) =
            hardware_device_with_lock(D3D11_CREATE_DEVICE_BGRA_SUPPORT)?;
        let vs_blob = compile_shader(s!("vs_main"), s!("vs_4_0"))?;
        let mut vs = None;
        device.CreateVertexShader(shader_bytes(&vs_blob), None, Some(&mut vs))?;
        let vs = vs.ok_or_else(|| Error::from(E_UNEXPECTED))?;

        let ps_entry = match (color, hdr_tonemap_sdr) {
            (VideoColor::Bt709Limited, _) => s!("ps_nv12_limited"),
            (VideoColor::Bt709Full, _) => s!("ps_nv12_full"),
            (VideoColor::Hdr10, false) => s!("ps_p010"),
            (VideoColor::Hdr10, true) => s!("ps_p010_tonemap_sdr"),
            (VideoColor::Bt709Limited444, _) => s!("ps_ayuv_limited"),
            (VideoColor::Bt709Full444, _) => s!("ps_ayuv_full"),
            (VideoColor::Hdr10444, false) => s!("ps_y410"),
            (VideoColor::Hdr10444, true) => s!("ps_y410_tonemap_sdr"),
        };
        let ps_blob = compile_shader(ps_entry, s!("ps_4_0"))?;
        let mut ps = None;
        device.CreatePixelShader(shader_bytes(&ps_blob), None, Some(&mut ps))?;
        let ps = ps.ok_or_else(|| Error::from(E_UNEXPECTED))?;

        let ps_rgba_blob = compile_shader(s!("ps_rgba"), s!("ps_4_0"))?;
        let mut ps_rgba = None;
        device.CreatePixelShader(shader_bytes(&ps_rgba_blob), None, Some(&mut ps_rgba))?;
        let ps_rgba = ps_rgba.ok_or_else(|| Error::from(E_UNEXPECTED))?;

        let mut sampler = None;
        device.CreateSamplerState(
            &D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxLOD: f32::MAX,
                ..Default::default()
            },
            Some(&mut sampler),
        )?;
        let sampler = sampler.ok_or_else(|| Error::from(E_UNEXPECTED))?;

        Ok(Self {
            device,
            context,
            context_lock,
            vs,
            ps,
            ps_rgba,
            sampler,
            color,
            inputs: None,
            gpu_srvs: Vec::new(),
            cached_rtv: None,
        })
    }

    fn clear_rtv_cache(&mut self) {
        self.cached_rtv = None;
    }

    unsafe fn gpu_srvs_for(
        &mut self,
        frame: &GpuFrame,
    ) -> Result<(
        ID3D11ShaderResourceView,
        Option<ID3D11ShaderResourceView>,
        bool,
    )> {
        if !video_color_matches_gpu_format(self.color, frame.format()) {
            return Err(Error::from(DXGI_ERROR_UNSUPPORTED));
        }
        let is_rgba = frame.format() == DXGI_FORMAT_B8G8R8A8_UNORM;
        // Release cached SRVs and textures from previous resolutions/formats immediately.
        self.gpu_srvs.retain(|e| {
            e.width == frame.width && e.height == frame.height && e.format == frame.format()
        });
        let raw = frame.texture().as_raw() as usize;
        if let Some(entry) = self.gpu_srvs.iter().find(|e| e.texture_raw == raw) {
            return Ok((entry.y_srv.clone(), entry.uv_srv.clone(), is_rgba));
        }
        let (y_fmt, uv_fmt) = match frame.format() {
            DXGI_FORMAT_NV12 => (DXGI_FORMAT_R8_UNORM, Some(DXGI_FORMAT_R8G8_UNORM)),
            DXGI_FORMAT_P010 => (DXGI_FORMAT_R16_UNORM, Some(DXGI_FORMAT_R16G16_UNORM)),
            DXGI_FORMAT_B8G8R8A8_UNORM => (DXGI_FORMAT_B8G8R8A8_UNORM, None),
            _ => return Err(Error::from(DXGI_ERROR_UNSUPPORTED)),
        };
        let mut y_srv = None;
        self.device.CreateShaderResourceView(
            frame.texture(),
            Some(&D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: y_fmt,
                ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_SRV {
                        MostDetailedMip: 0,
                        MipLevels: 1,
                    },
                },
            }),
            Some(&mut y_srv),
        )?;
        let y_srv = y_srv.ok_or_else(|| Error::from(E_UNEXPECTED))?;
        let uv_srv = match uv_fmt {
            Some(uv_fmt) => {
                let mut uv_srv = None;
                self.device.CreateShaderResourceView(
                    frame.texture(),
                    Some(&D3D11_SHADER_RESOURCE_VIEW_DESC {
                        Format: uv_fmt,
                        ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
                        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture2D: D3D11_TEX2D_SRV {
                                MostDetailedMip: 0,
                                MipLevels: 1,
                            },
                        },
                    }),
                    Some(&mut uv_srv),
                )?;
                Some(uv_srv.ok_or_else(|| Error::from(E_UNEXPECTED))?)
            }
            None => None,
        };
        if self.gpu_srvs.len() >= 8 {
            self.gpu_srvs.remove(0);
        }
        self.gpu_srvs.push(GpuSrvEntry {
            texture_raw: raw,
            width: frame.width,
            height: frame.height,
            format: frame.format(),
            _texture: frame.texture().clone(),
            y_srv: y_srv.clone(),
            uv_srv: uv_srv.clone(),
        });
        Ok((y_srv, uv_srv, is_rgba))
    }

    unsafe fn blit_gpu(
        &mut self,
        frame: &GpuFrame,
        target: (u32, u32),
        draw_viewport: Option<(f32, f32, f32, f32)>,
        destination: &ID3D11Texture2D,
    ) -> Result<()> {
        let (y_srv, uv_srv, is_rgba) = self.gpu_srvs_for(frame)?;
        let ps = if is_rgba {
            self.ps_rgba.clone()
        } else {
            self.ps.clone()
        };
        self.draw_planes(y_srv, uv_srv, target, draw_viewport, destination, &ps)
    }

    unsafe fn draw_planes(
        &mut self,
        y_srv: ID3D11ShaderResourceView,
        uv_srv: Option<ID3D11ShaderResourceView>,
        target: (u32, u32),
        draw_viewport: Option<(f32, f32, f32, f32)>,
        destination: &ID3D11Texture2D,
        ps: &ID3D11PixelShader,
    ) -> Result<()> {
        let key = destination.as_raw() as usize;
        let rtv = match &self.cached_rtv {
            Some((cached_key, cached_rtv)) if *cached_key == key => cached_rtv.clone(),
            _ => {
                let mut rtv = None;
                self.device
                    .CreateRenderTargetView(destination, None, Some(&mut rtv))?;
                let rtv = rtv.ok_or_else(|| Error::from(E_UNEXPECTED))?;
                self.cached_rtv = Some((key, rtv.clone()));
                rtv
            }
        };

        let (top_left_x, top_left_y, vp_w, vp_h) =
            draw_viewport.unwrap_or((0.0, 0.0, target.0 as f32, target.1 as f32));
        let viewport = D3D11_VIEWPORT {
            TopLeftX: top_left_x,
            TopLeftY: top_left_y,
            Width: vp_w.max(1.0),
            Height: vp_h.max(1.0),
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let srvs = [Some(y_srv), uv_srv];
        let _ctx_guard = self
            .context_lock
            .as_ref()
            .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));
        self.context.OMSetRenderTargets(Some(&[Some(rtv)]), None);
        self.context.RSSetViewports(Some(&[viewport]));
        self.context
            .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        self.context.VSSetShader(&self.vs, None);
        self.context.PSSetShader(ps, None);
        self.context
            .PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
        self.context.PSSetShaderResources(0, Some(&srvs));
        self.context.Draw(3, 0);
        self.context.PSSetShaderResources(0, Some(&[None, None]));
        self.context.OMSetRenderTargets(None, None);
        Ok(())
    }

    unsafe fn blit(
        &mut self,
        data: &[u8],
        source: (u32, u32),
        target: (u32, u32),
        draw_viewport: Option<(f32, f32, f32, f32)>,
        destination: &ID3D11Texture2D,
    ) -> Result<()> {
        validate_size(source)?;
        let stride = source.0 * self.color.bytes_per_sample();
        let rows = if self.color.packed_444() {
            source.1
        } else {
            source.1 + source.1 / 2
        };
        let size = stride * rows;
        if source.0 % 2 != 0 || source.1 % 2 != 0 || data.len() != size as usize {
            return Err(Error::from(E_INVALIDARG));
        }
        if self
            .inputs
            .as_ref()
            .is_none_or(|cached| cached.source != source)
        {
            self.inputs = Some(self.create_inputs(source)?);
        }
        let active = self
            .inputs
            .as_ref()
            .ok_or_else(|| Error::from(E_UNEXPECTED))?;

        let y_bytes = (stride * source.1) as usize;
        {
            let _ctx_guard = self
                .context_lock
                .as_ref()
                .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));
            upload_dynamic_plane(&self.context, &active.y, &data[..y_bytes], stride, source.1)?;
            if let Some((uv_tex, _)) = &active.uv {
                upload_dynamic_plane(
                    &self.context,
                    uv_tex,
                    &data[y_bytes..],
                    stride,
                    source.1 / 2,
                )?;
            }
        }

        let ps = self.ps.clone();
        self.draw_planes(
            active.y_srv.clone(),
            active.uv.as_ref().map(|(_, srv)| srv.clone()),
            target,
            draw_viewport,
            destination,
            &ps,
        )
    }

    unsafe fn create_inputs(&self, source: (u32, u32)) -> Result<InputTextures> {
        let (y_fmt, uv_fmt) = match self.color {
            VideoColor::Bt709Limited | VideoColor::Bt709Full => {
                (DXGI_FORMAT_R8_UNORM, Some(DXGI_FORMAT_R8G8_UNORM))
            }
            VideoColor::Hdr10 => (DXGI_FORMAT_R16_UNORM, Some(DXGI_FORMAT_R16G16_UNORM)),
            VideoColor::Bt709Limited444 | VideoColor::Bt709Full444 => {
                (DXGI_FORMAT_R8G8B8A8_UNORM, None)
            }
            VideoColor::Hdr10444 => (DXGI_FORMAT_R10G10B10A2_UNORM, None),
        };
        let (y, y_srv) = create_dynamic_plane(&self.device, source, y_fmt)?;
        let uv = match uv_fmt {
            Some(fmt) => Some(create_dynamic_plane(
                &self.device,
                (source.0 / 2, source.1 / 2),
                fmt,
            )?),
            None => None,
        };
        Ok(InputTextures {
            y,
            y_srv,
            uv,
            source,
        })
    }
}

unsafe fn create_dynamic_plane(
    device: &ID3D11Device,
    size: (u32, u32),
    format: DXGI_FORMAT,
) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
    let mut texture = None;
    device.CreateTexture2D(
        &D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            ..Default::default()
        },
        None,
        Some(&mut texture),
    )?;
    let texture = texture.ok_or_else(|| Error::from(E_UNEXPECTED))?;
    let mut srv = None;
    device.CreateShaderResourceView(&texture, None, Some(&mut srv))?;
    let srv = srv.ok_or_else(|| Error::from(E_UNEXPECTED))?;
    Ok((texture, srv))
}

unsafe fn upload_dynamic_plane(
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
    data: &[u8],
    row_bytes: u32,
    rows: u32,
) -> Result<()> {
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    context.Map(texture, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
    let dst_pitch = mapped.RowPitch as usize;
    let src_pitch = row_bytes as usize;
    let dst = mapped.pData.cast::<u8>();
    if dst_pitch == src_pitch {
        ptr::copy_nonoverlapping(data.as_ptr(), dst, src_pitch * rows as usize);
    } else {
        for row in 0..rows as usize {
            ptr::copy_nonoverlapping(
                data.as_ptr().add(row * src_pitch),
                dst.add(row * dst_pitch),
                src_pitch,
            );
        }
    }
    context.Unmap(texture, 0);
    Ok(())
}

fn measure_blit_excluding_present<E>(
    blit: impl FnOnce() -> std::result::Result<(), E>,
    present: impl FnOnce() -> std::result::Result<(), E>,
) -> std::result::Result<Duration, E> {
    let blit_started = Instant::now();
    blit()?;
    let blit_duration = blit_started.elapsed();
    present()?;
    Ok(blit_duration)
}

fn validate_size((width, height): (u32, u32)) -> Result<()> {
    if (1..=8192).contains(&width) && (1..=8192).contains(&height) {
        Ok(())
    } else {
        Err(Error::from(E_INVALIDARG))
    }
}

#[cfg(test)]
fn texture_desc(size: (u32, u32), format: DXGI_FORMAT) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires D3D11 video processing on the active graphics adapter"]
    fn hardware_scaling_preserves_sdr_full_and_limited_range() {
        let limited = gpu_colors(VideoColor::Bt709Limited, 16, 235, 128);
        let full = gpu_colors(VideoColor::Bt709Full, 16, 235, 128);
        for channel in [0, 8, 16] {
            let byte = |pixel: u32| (pixel >> channel) & 255;
            assert!(
                byte(limited.0) <= 2 && byte(limited.1) >= 253,
                "{limited:08x?}"
            );
            assert!(
                byte(full.0).abs_diff(16) <= 2 && byte(full.1).abs_diff(235) <= 2,
                "{full:08x?}"
            );
        }
    }

    #[test]
    #[ignore = "requires D3D11 HDR10 video processing on the active graphics adapter"]
    fn hardware_p010_conversion_produces_ten_bit_rgb() {
        let pixels = gpu_colors(VideoColor::Hdr10, 64, 940, 512);
        for channel in [0, 10, 20] {
            let component = |pixel: u32| (pixel >> channel) & 1023;
            assert!(
                component(pixels.0) <= 8 && component(pixels.1) >= 1015,
                "{pixels:08x?}"
            );
        }
    }

    #[test]
    #[ignore = "requires HEVC RExt decoding and AYUV/Y410 video processing on the graphics adapter"]
    fn decoded_ayuv_and_y410_keep_adjacent_chroma_in_gpu_output() {
        use crate::{Codec, Decoder444, Packed444Format};

        let size = (640, 360);
        for (format, clip, color) in [
            (
                Packed444Format::Ayuv,
                &include_bytes!("../test-data/chroma444-8.hevc")[..],
                VideoColor::Bt709Limited444,
            ),
            (
                Packed444Format::Y410,
                &include_bytes!("../test-data/chroma444-10.hevc")[..],
                VideoColor::Hdr10444,
            ),
        ] {
            let mut decoder = Decoder444::open(Codec::Hevc, format, size.0, size.1, 30).unwrap();
            let mut frames = decoder.push(clip, 33_333).unwrap();
            frames.extend(decoder.finish().unwrap());
            assert_eq!(frames.len(), 1);
            let pixels = gpu_pixels(
                color,
                &frames[0].bytes,
                size,
                size,
                [(32, 32), (33, 32), (32, 33), (33, 33)],
            );
            let (blue, red, delta) = match format {
                Packed444Format::Ayuv => (0, 16, 80),
                Packed444Format::Y410 => (20, 0, 320),
            };
            let mask = if color.hdr() { 1023 } else { 255 };
            assert!(
                ((pixels[1] >> blue) & mask) > ((pixels[0] >> blue) & mask) + delta,
                "{format:?}: {pixels:08x?}"
            );
            assert!(
                ((pixels[2] >> red) & mask) > ((pixels[0] >> red) & mask) + delta,
                "{format:?}: {pixels:08x?}"
            );
            assert!(
                ((pixels[3] >> blue) & mask) > ((pixels[2] >> blue) & mask) + delta,
                "{format:?}: {pixels:08x?}"
            );
            assert!(
                ((pixels[3] >> red) & mask) > ((pixels[1] >> red) & mask) + delta,
                "{format:?}: {pixels:08x?}"
            );
        }
    }

    fn gpu_colors(color: VideoColor, dark: u16, light: u16, neutral: u16) -> (u32, u32) {
        const SOURCE: (u32, u32) = (128, 72);
        const TARGET: (u32, u32) = (192, 108);
        let pixels = SOURCE.0 * SOURCE.1;
        let mut data = Vec::new();
        for index in 0..(pixels + pixels / 2) {
            let value = if index >= pixels {
                neutral
            } else if index % SOURCE.0 < SOURCE.0 / 2 {
                dark
            } else {
                light
            };
            if color == VideoColor::Hdr10 {
                data.extend_from_slice(&(value << 6).to_le_bytes());
            } else {
                data.push(value as u8);
            }
        }
        let [dark, light] = gpu_pixels(
            color,
            &data,
            SOURCE,
            TARGET,
            [
                (TARGET.0 / 4, TARGET.1 / 2),
                (TARGET.0 / 4 * 3, TARGET.1 / 2),
            ],
        );
        (dark, light)
    }

    fn gpu_pixels<const COUNT: usize>(
        color: VideoColor,
        data: &[u8],
        source: (u32, u32),
        target: (u32, u32),
        points: [(u32, u32); COUNT],
    ) -> [u32; COUNT] {
        unsafe {
            let mut gpu = VideoProcessor::new(color).unwrap();
            let (_, _, format, _) = color.format();
            let mut texture = None;
            gpu.device
                .CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                        ..texture_desc(target, format)
                    },
                    None,
                    Some(&mut texture),
                )
                .unwrap();
            let texture = texture.unwrap();
            gpu.blit(data, source, target, None, &texture).unwrap();

            let mut staging = None;
            gpu.device
                .CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        Usage: D3D11_USAGE_STAGING,
                        ..texture_desc(target, format)
                    },
                    None,
                    Some(&mut staging),
                )
                .unwrap();
            let staging = staging.unwrap();
            gpu.context.CopyResource(&staging, &texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .unwrap();
            let result = points.map(|(x, y)| {
                let address = mapped
                    .pData
                    .cast::<u8>()
                    .add((mapped.RowPitch * y + x * 4) as usize);
                u32::from_le(address.cast::<u32>().read_unaligned())
            });
            gpu.context.Unmap(&staging, 0);
            result
        }
    }

    #[test]
    fn hdr_color_space_rejects_sdr_display_and_set_failure() {
        let unsupported = check_color_space_support_result(true, Ok(0));
        assert_eq!(unsupported.unwrap_err().code(), DXGI_ERROR_UNSUPPORTED);

        let set_failed = set_color_space_result(true, Err(Error::from(DXGI_ERROR_UNSUPPORTED)));
        assert_eq!(set_failed.unwrap_err().code(), DXGI_ERROR_UNSUPPORTED);

        let hdr_not_avail =
            set_color_space_result(true, Err(Error::from(DXGI_ERROR_NOT_CURRENTLY_AVAILABLE)));
        assert_eq!(
            hdr_not_avail.unwrap_err().code(),
            DXGI_ERROR_NOT_CURRENTLY_AVAILABLE
        );

        // SDR path keeps tolerating DXGI_ERROR_NOT_CURRENTLY_AVAILABLE.
        assert!(
            set_color_space_result(false, Err(Error::from(DXGI_ERROR_NOT_CURRENTLY_AVAILABLE)))
                .is_ok()
        );
        assert!(check_color_space_support_result(
            true,
            Ok(DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT.0 as u32)
        )
        .is_ok());
    }

    #[test]
    fn parses_hdr10_status_payload_including_host_full_frame_fallback() {
        assert_eq!(Hdr10Metadata::from_hdr_status_payload(&[0; 27]), None);
        assert_eq!(Hdr10Metadata::from_hdr_status_payload(&[1; 10]), None);
        let mut all_zero_enabled = [0u8; 27];
        all_zero_enabled[0] = 1;
        assert_eq!(Hdr10Metadata::from_hdr_status_payload(&all_zero_enabled), None);

        let fields: [u16; 13] = [
            35400, 14600, 8500, 39850, 6550, 2300, 15635, 16450, 1000, 500, 800, 0, 400,
        ];
        let mut payload = [0u8; 27];
        payload[0] = 1;
        for (chunk, value) in payload[1..].chunks_exact_mut(2).zip(fields) {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        let parsed = Hdr10Metadata::from_hdr_status_payload(&payload).unwrap();
        assert_eq!(parsed.red_primary, [35400, 14600]);
        assert_eq!(parsed.green_primary, [8500, 39850]);
        assert_eq!(parsed.blue_primary, [6550, 2300]);
        assert_eq!(parsed.white_point, [15635, 16450]);
        assert_eq!(parsed.max_mastering_luminance, 1000);
        assert_eq!(parsed.min_mastering_luminance, 500);
        assert_eq!(parsed.max_content_light_level, 800);
        assert_eq!(parsed.max_frame_average_light_level, 400);
    }

    #[test]
    fn render_ms_timing_excludes_vsync_present_wait() {
        let blit_duration = measure_blit_excluding_present::<()>(
            || Ok(()),
            || {
                std::thread::sleep(Duration::from_millis(20));
                Ok(())
            },
        )
        .unwrap();
        assert!(
            blit_duration < Duration::from_millis(10),
            "blit duration {blit_duration:?} must exclude Present() VSync wait"
        );
    }

    #[test]
    fn gpu_zero_copy_format_validation_matches_presenter_color_mode() {
        assert!(video_color_matches_gpu_format(
            VideoColor::Bt709Limited,
            DXGI_FORMAT_NV12
        ));
        assert!(video_color_matches_gpu_format(
            VideoColor::Bt709Full,
            DXGI_FORMAT_NV12
        ));
        assert!(video_color_matches_gpu_format(
            VideoColor::Hdr10,
            DXGI_FORMAT_P010
        ));
        assert!(!video_color_matches_gpu_format(
            VideoColor::Bt709Limited,
            DXGI_FORMAT_P010
        ));
        assert!(!video_color_matches_gpu_format(
            VideoColor::Hdr10,
            DXGI_FORMAT_NV12
        ));
        assert!(!video_color_matches_gpu_format(
            VideoColor::Bt709Limited444,
            DXGI_FORMAT_AYUV
        ));
        assert!(!video_color_matches_gpu_format(
            VideoColor::Hdr10444,
            DXGI_FORMAT_Y410
        ));
        assert!(video_color_matches_gpu_format(
            VideoColor::Bt709Limited444,
            DXGI_FORMAT_B8G8R8A8_UNORM
        ));
    }

    #[test]
    fn frame_latency_timeout_and_occluded_status_are_handled_cleanly() {
        assert_eq!(frame_latency_timeout_ms_for_fps(240), 4);
        assert_eq!(frame_latency_timeout_ms_for_fps(144), 6);
        assert_eq!(frame_latency_timeout_ms_for_fps(60), 16);
        assert_eq!(frame_latency_timeout_ms_for_fps(30), 33);
        assert_eq!(
            format_dxgi_present_result(DXGI_STATUS_OCCLUDED_HR, Duration::from_millis(1)).unwrap(),
            PresentOutcome::Skipped
        );
        assert_eq!(
            format_dxgi_present_result(HRESULT(0), Duration::from_millis(2)).unwrap(),
            PresentOutcome::Presented(Duration::from_millis(2))
        );
    }

    #[test]
    fn format_dxgi_present_result_skips_occluded_and_was_still_drawing() {
        assert_eq!(
            format_dxgi_present_result(DXGI_STATUS_OCCLUDED_HR, Duration::from_millis(2)).unwrap(),
            PresentOutcome::Skipped
        );
        assert_eq!(
            format_dxgi_present_result(DXGI_ERROR_WAS_STILL_DRAWING, Duration::from_millis(2))
                .unwrap(),
            PresentOutcome::Skipped
        );
        assert_eq!(
            format_dxgi_present_result(HRESULT(0), Duration::from_millis(3)).unwrap(),
            PresentOutcome::Presented(Duration::from_millis(3))
        );
        assert!(format_dxgi_present_result(DXGI_ERROR_DEVICE_REMOVED, Duration::ZERO).is_err());
    }

    #[test]
    fn swap_chain_tearing_and_waitable_flags_match_vsync_mode() {
        let with_tearing = swap_chain_flags(true);
        assert_ne!(
            with_tearing.0 & DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0,
            0
        );
        assert_ne!(with_tearing.0 & DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0, 0);

        let without_tearing = swap_chain_flags(false);
        assert_ne!(
            without_tearing.0 & DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0,
            0
        );
        assert_eq!(without_tearing.0 & DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0, 0);

        assert_eq!(
            present_sync_and_flags(false, true),
            (0, DXGI_PRESENT_ALLOW_TEARING)
        );
        assert_eq!(present_sync_and_flags(false, false), (0, DXGI_PRESENT(0)));
        assert_eq!(present_sync_and_flags(true, true), (1, DXGI_PRESENT(0)));
        assert_eq!(present_sync_and_flags(true, false), (1, DXGI_PRESENT(0)));

        // VSync off must never block on the frame-latency waitable handle.
        assert_eq!(frame_latency_wait_ms(false, 16), 0);
        // VSync on waits at least 50ms outside the D3D11 lock so 59.94Hz/30Hz/24Hz
        // displays never spuriously time out even when stream FPS is 90/144/240.
        assert_eq!(frame_latency_wait_ms(true, 16), 50);
        assert_eq!(frame_latency_wait_ms(true, 4), 50);
        assert_eq!(frame_latency_wait_ms(true, 60), 62);
        assert_eq!(frame_latency_wait_ms(true, 120), 100);
    }

    #[test]
    fn vsync_waitable_timeout_skips_present_and_90fps_on_60hz_budget_covers_vblank() {
        use windows_sys::Win32::Foundation::{WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};

        // 90fps stream on a 59.94Hz/60Hz monitor (16.683ms VBlank):
        // wait budget must exceed a full VBlank period to avoid spurious timeouts.
        let fps90_period_ms = frame_latency_timeout_ms_for_fps(90);
        assert_eq!(fps90_period_ms, 11);
        let vsync_wait_ms = frame_latency_wait_ms(true, fps90_period_ms);
        assert!(
            vsync_wait_ms >= 50,
            "90fps VSync wait budget ({vsync_wait_ms}ms) must cover >=1 full 59.94Hz/30Hz/24Hz VBlank"
        );
        assert_eq!(frame_latency_wait_ms(false, fps90_period_ms), 0);

        // With VSync enabled, only WAIT_OBJECT_0 allows calling Present(1, 0).
        assert!(!should_skip_present_after_latency_wait(true, WAIT_OBJECT_0));
        assert!(should_skip_present_after_latency_wait(true, WAIT_TIMEOUT));
        assert!(should_skip_present_after_latency_wait(true, WAIT_FAILED));

        // With VSync disabled, non-blocking tearing/immediate present never skips on timeout.
        assert!(!should_skip_present_after_latency_wait(false, WAIT_OBJECT_0));
        assert!(!should_skip_present_after_latency_wait(false, WAIT_TIMEOUT));
    }

    #[test]
    fn hdr_sdr_tonemap_shaders_compile_cleanly() {
        unsafe {
            assert!(compile_shader(s!("ps_p010_tonemap_sdr"), s!("ps_4_0")).is_ok());
            assert!(compile_shader(s!("ps_y410_tonemap_sdr"), s!("ps_4_0")).is_ok());
            assert!(compile_shader(s!("ps_rgba"), s!("ps_4_0")).is_ok());
        }
    }
}
