use super::{
    cursor, encoder_path, hdr,
    source::{
        capture_start_timeout, order_capture_sources, secure_desktop_active, spawn_dxgi_sdr_helper,
        CaptureChild, DesktopSource, DesktopWorker, EncoderInput, NativeFeed,
        CAPTURE_START_TIMEOUT,
    },
    Mode,
};
use crate::{
    codec::{vendor_frames::VendorFrames, Codec},
    colorspace::WgcMode,
    encoded_frame::EncodedFrame,
    encoder_policy::Backend,
    video_control::RateRequest,
};
use anyhow::{ensure, Context, Result};
use std::{
    collections::VecDeque,
    io::{BufReader, Write},
    process::{Command, Stdio},
    sync::{mpsc, Arc},
    thread,
    time::{Duration, Instant},
};

fn capture_vendor_mismatch(encoder: Backend, adapter: &str) -> bool {
    let name = adapter.trim().to_ascii_lowercase();
    if name.is_empty() {
        return false;
    }
    match encoder {
        Backend::Nvenc => !name.contains("nvidia"),
        Backend::QuickSync => !name.contains("intel"),
        Backend::AmdVce => !name.contains("amd") && !name.contains("radeon"),
        _ => false,
    }
}

fn requires_native_capture(adaptive: bool, has_native: bool, cross_vendor: bool) -> bool {
    adaptive && has_native && !cross_vendor
}

#[test]
fn adaptive_capture_permits_raw_input_on_a_different_vendor() {
    for (backend, adapter, required) in [
        (Backend::Nvenc, "Intel Graphics", false),
        (Backend::Nvenc, "NVIDIA GeForce", true),
        (Backend::QuickSync, "AMD Radeon", false),
        (Backend::AmdVce, "AMD Radeon", true),
        (Backend::Nvenc, "", true),
    ] {
        let mismatch = capture_vendor_mismatch(backend, adapter);
        assert_eq!(requires_native_capture(true, true, mismatch), required);
        assert!(!requires_native_capture(false, true, mismatch));
    }
}

// Account for every encoder/input variant against one source budget.
// Keep a separate share of the secure recovery window for GDI.
fn before_gdi_deadline(now: Instant, end: Instant, sources_before_gdi: usize) -> Instant {
    let remaining = end.saturating_duration_since(now);
    now + (remaining / (sources_before_gdi as u32 + 1)).min(Duration::from_millis(1800))
}

#[test]
fn secure_capture_reserves_gdi_time_even_after_slow_native_and_duplication() {
    let start = Instant::now();
    let end = start + Duration::from_secs(6);
    let native = before_gdi_deadline(start, end, 2);
    let duplication = before_gdi_deadline(native, end, 1);
    assert!(end - duplication >= Duration::from_millis(2400));
    assert_eq!(before_gdi_deadline(end, end, 1), end);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CaptureTargetContext {
    pub(super) output_index: u32,
    pub(super) display_name: String,
    pub(super) adapter_name: String,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) hz: u32,
}

impl CaptureTargetContext {
    pub(super) fn format_log(&self) -> String {
        let display = if self.display_name.is_empty() {
            "<unknown>"
        } else {
            self.display_name.as_str()
        };
        let adapter = if self.adapter_name.is_empty() {
            "<unknown>"
        } else {
            self.adapter_name.as_str()
        };
        if self.hz > 0 {
            format!(
                "output={} display={} adapter=\"{}\" mode={}x{}@{}Hz",
                self.output_index, display, adapter, self.width, self.height, self.hz
            )
        } else {
            format!(
                "output={} display={} adapter=\"{}\" mode={}x{}",
                self.output_index, display, adapter, self.width, self.height
            )
        }
    }
}

pub(super) struct Capture {
    pub(super) child: CaptureChild,
    pub(super) last_sent: Option<crate::video_control::SentPictures>,
    pub(super) rate_request: Option<(RateRequest, Instant, mpsc::Sender<Result<bool>>)>,
    pub(super) queued_rate_requests: VecDeque<(RateRequest, mpsc::Sender<Result<bool>>)>,
    pub(super) desktop: Option<DesktopWorker>,
    pub(super) shared: Option<NativeFeed>,
    pub(super) hardware: Option<VendorFrames>,
    pub(super) cursor_visible: bool,
    pub(super) secure_desktop: bool,
    pub(super) source: DesktopSource,
    pub(super) output_id: Option<String>,
    pub(super) hdr: Option<hdr::Metadata>,
    pub(super) first: Option<EncodedFrame>,
    pub(super) clock: Option<(Duration, Instant)>,
    pub(super) frames: crate::capture_queue::Receiver,
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.abort_pending_rate_requests("desktop capture stopped");
        if self.shared.is_some() {
            self.child.stop_gracefully();
        } else {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
impl Capture {
    pub(super) fn sync_cursor(&mut self) {
        let visible = cursor::visible();
        if visible == self.cursor_visible {
            return;
        }
        if let Some(feed) = &self.shared {
            feed.publisher.set_cursor(visible);
            self.cursor_visible = visible;
            return;
        }
        let stdin = match &mut self.desktop {
            Some(raw) => raw.0.stdin_mut(),
            None => self.child.stdin_mut(),
        };
        if let Some(pipe) = stdin {
            if let Err(error) = writeln!(pipe, "cursor {}", u8::from(visible)) {
                eprintln!("Capture cursor update failed: {error}");
            }
        }
        self.cursor_visible = visible;
    }

    pub(super) fn sent(&mut self, frame: &EncodedFrame, next_wire: u32) {
        self.record_sent(frame.native_index, next_wire);
    }

    pub(super) fn record_sent(&mut self, native_index: Option<u64>, next_wire: u32) {
        self.last_sent = native_index.map(|index| {
            crate::video_control::SentPictures::record(self.last_sent, next_wire - 1, index)
        });
    }
    pub(super) fn native_rate(&self) -> bool {
        matches!(self.source, DesktopSource::Native { .. })
    }
    pub(super) fn has_pending_rate_request(&self) -> bool {
        self.rate_request.is_some() || !self.queued_rate_requests.is_empty()
    }
    pub(super) fn abort_pending_rate_requests(&mut self, reason: &'static str) {
        if let Some((_, _, reply)) = self.rate_request.take() {
            let _ = reply.send(Err(anyhow::anyhow!(reason)));
        }
        while let Some((_, reply)) = self.queued_rate_requests.pop_front() {
            let _ = reply.send(Err(anyhow::anyhow!(reason)));
        }
    }
    fn dispatch_rate_request_now(
        &mut self,
        request: RateRequest,
        reply: mpsc::Sender<Result<bool>>,
    ) {
        let result = self
            .child
            .stdin_mut()
            .context("missing NVENC control pipe")
            .and_then(|pipe| {
                Ok(match request {
                    RateRequest::Manual(target) => writeln!(pipe, "rate {target}")?,
                    RateRequest::Adaptive(on) => writeln!(pipe, "adaptive {}", u8::from(on))?,
                })
            });
        match result {
            Ok(()) => self.rate_request = Some((request, Instant::now(), reply)),
            Err(err) => {
                let _ = reply.send(Err(err));
                while let Some((_, next_reply)) = self.queued_rate_requests.pop_front() {
                    let _ = next_reply.send(Err(anyhow::anyhow!("missing NVENC control pipe")));
                }
            }
        }
    }
    pub(super) fn request_rate(&mut self, request: RateRequest, reply: mpsc::Sender<Result<bool>>) {
        if !matches!(self.source, DesktopSource::Native { .. }) {
            let _ = reply.send(Ok(false));
            return;
        }
        if self.rate_request.is_some() {
            self.queued_rate_requests.push_back((request, reply));
            return;
        }
        self.dispatch_rate_request_now(request, reply);
    }
    pub(super) fn rate_applied(&mut self, ack: (RateRequest, u32), mode: &mut Mode) -> Result<()> {
        let (request, _, reply) = self
            .rate_request
            .take()
            .context("unexpected NVENC rate reply")?;
        ensure!(
            ack.0 == request && (ack.1 == 0 || ack.1 == request.confirmed()),
            "mismatched NVENC rate reply"
        );
        if ack.1 != 0 {
            match request {
                RateRequest::Manual(kbps) => mode.set_bitrate(kbps),
                RateRequest::Adaptive(on) => mode.adaptive = on,
            }
            let _ = reply.send(Ok(true));
        } else {
            let _ = reply.send(Err(anyhow::anyhow!(
                "{:?} declined the target",
                mode.encoder
            )));
        }
        if let Some((next_request, next_reply)) = self.queued_rate_requests.pop_front() {
            self.dispatch_rate_request_now(next_request, next_reply);
        }
        Ok(())
    }
    pub(super) fn presentation_time(&mut self, pts: Option<Duration>) -> Option<Instant> {
        let pts = pts?;
        let now = Instant::now();
        let native = self.native_rate();
        let (first, origin) = self.clock.get_or_insert((pts, now));
        if pts < *first {
            *first = pts;
            *origin = now;
            return Some(now);
        }
        let delta = pts - *first;
        // Native NVENC/AMF timestamps track real capture time (150 ms tolerance),
        // whereas FFmpeg raw-pipe inputs synthesize fixed-rate PTS that drifts
        // whenever WGC runs slightly below target FPS (e.g. 58 vs 60 FPS).
        let max_drift = if native {
            Duration::from_millis(150)
        } else {
            Duration::from_millis(35)
        };
        if let Some(candidate_origin) = now.checked_sub(delta) {
            if candidate_origin < *origin {
                *origin = candidate_origin;
            } else if now.saturating_duration_since(*origin + delta) > max_drift {
                // Re-anchor when the upstream source produces fewer frames per second than requested.
                *origin = candidate_origin;
            }
        }
        Some(origin.checked_add(delta)?.min(now))
    }

    pub(super) fn start(
        m: Mode,
        output: Option<&str>,
        capture: Option<&str>,
        adapter: Option<&str>,
        deadline: Option<Instant>,
        feeds: Option<&Arc<crate::shared_capture::CaptureFeeds>>,
    ) -> Result<(Self, crate::input::PointerTarget)> {
        Self::start_with_notice(m, output, capture, adapter, deadline, true, feeds, |_| Ok(()))
    }

    pub(super) fn start_with_notice(
        m: Mode,
        output: Option<&str>,
        capture: Option<&str>,
        adapter: Option<&str>,
        deadline: Option<Instant>,
        wake_idle_desktop: bool,
        feeds: Option<&Arc<crate::shared_capture::CaptureFeeds>>,
        mut notify_hdr: impl FnMut(Option<hdr::Metadata>) -> Result<()>,
    ) -> Result<(Self, crate::input::PointerTarget)> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Dxgi::{
            Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, IDXGIOutput6,
        };
        if wake_idle_desktop {
            crate::display_power::wake();
            let _ = crate::secure_input_client::wake_display();
        }
        let mut target = crate::display::capture_target(output, adapter)?;
        let wake_delay = Duration::from_millis(500);
        if target.is_none() && wake_idle_desktop {
            for _ in 0..6 {
                if !deadline.is_none_or(|until| Instant::now() + wake_delay < until) {
                    break;
                }
                crate::display_power::wake();
                let _ = crate::secure_input_client::wake_display();
                thread::sleep(wake_delay);
                target = crate::display::capture_target(output, adapter)?;
                if target.is_some() {
                    break;
                }
            }
        }
        let (index, selected) = target.context("no active output matches the capture selection")?;
        let desc = selected.desc;
        let display_name = crate::capture_topology::utf16_text(&desc.DeviceName);
        let display_mode = crate::display::current_mode(&desc.DeviceName);
        let target_ctx = CaptureTargetContext {
            output_index: index,
            display_name: display_name.clone(),
            adapter_name: selected.adapter_name.clone(),
            width: display_mode.map(|d| d.dmPelsWidth).unwrap_or_else(|| {
                (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left).unsigned_abs()
            }),
            height: display_mode.map(|d| d.dmPelsHeight).unwrap_or_else(|| {
                (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top).unsigned_abs()
            }),
            hz: display_mode.map(|d| d.dmDisplayFrequency).unwrap_or(0),
        };
        let output_id = output.map(str::to_owned).or_else(|| {
            let id = crate::display::unique_id_for_name(&display_name)?;
            crate::capture_topology::ensure_current(&selected.factory).ok()?;
            Some(id)
        });
        let space = selected.output
            .cast::<IDXGIOutput6>()
            .and_then(|o| unsafe { o.GetDesc1() })
            .ok();
        let hdr = space.filter(|d| d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020);
        let pq = m.main10 && hdr.is_some();
        let wgc_color = WgcMode::for_output(hdr.is_some(), m.main10);
        let primary = DesktopSource::GraphicsCapture {
            index,
            monitor: desc.Monitor.0 as usize,
            color: wgc_color,
        };
        ensure!(
            !m.main10 || space.is_some(),
            "display color space unavailable"
        );
        let duplication = DesktopSource::Duplication {
            index,
            monitor: desc.Monitor.0 as usize,
            scrgb: hdr.is_some(),
            pq,
        };
        let gdi = DesktopSource::Gdi {
            monitor: desc.Monitor.0 as usize,
            name: desc.DeviceName,
        };
        let secure_desktop = secure_desktop_active();
        let automatic = [&primary, &duplication, &gdi];
        let unknown = [&primary, &gdi];
        let sources = match capture {
            _ if secure_desktop => &automatic[1..],
            None | Some("") if space.is_none() => &unknown[..],
            None | Some("") => &automatic[..],
            Some("ddx") => &automatic[1..2],
            Some("wgc") => &automatic[..1],
            Some(other) => anyhow::bail!("unsupported Windows capture setting: {other}"),
        };
        let native_wgc = DesktopSource::Native {
            method: wgc_color.method(),
            index,
            monitor: desc.Monitor.0 as usize,
        };
        let native_duplication = DesktopSource::Native {
            method: if m.main10 && hdr.is_some() {
                "scrgb-pq"
            } else if hdr.is_some() {
                "scrgb"
            } else {
                "ddx"
            },
            index,
            monitor: desc.Monitor.0 as usize,
        };
        let ordered = order_capture_sources(
            sources,
            m.encoder,
            m.main10,
            m.chroma444,
            secure_desktop,
            &native_wgc,
            &native_duplication,
        );
        let metadata = hdr.filter(|_| m.main10).map(|desc| {
            hdr::Metadata::from_luminance(
                desc.MaxLuminance,
                desc.MinLuminance,
                desc.MaxFullFrameLuminance,
            )
        });
        if m.control_v13 {
            // Publish enabled or disabled before opening the encoder so the
            // receiver can set its display mode before the first picture.
            notify_hdr(metadata)?;
        }
        let mut capture = Self::try_sources_with_context(
            m,
            &encoder_path()?,
            &ordered,
            deadline,
            wake_idle_desktop,
            secure_desktop,
            feeds,
            Some(&target_ctx),
        )?;
        eprintln!("Video capture output: {index} ({})", target_ctx.format_log());
        let effective_hdr = if matches!(capture.source, DesktopSource::Gdi { .. }) {
            if m.control_v13 && metadata.is_some() {
                let _ = notify_hdr(None);
            }
            None
        } else {
            metadata
        };
        capture.output_id = output_id;
        capture.hdr = effective_hdr;
        capture.secure_desktop = secure_desktop;
        Ok((
            capture,
            crate::input::PointerTarget {
                monitor: desc.Monitor.0 as usize,
                video: [m.width, m.height],
            },
        ))
    }

    pub(super) fn try_sources(
        m: Mode,
        executable: &std::path::Path,
        sources: &[&DesktopSource],
        deadline: Option<Instant>,
        wake_idle_desktop: bool,
        secure_desktop: bool,
        feeds: Option<&Arc<crate::shared_capture::CaptureFeeds>>,
    ) -> Result<Self> {
        Self::try_sources_with_context(
            m,
            executable,
            sources,
            deadline,
            wake_idle_desktop,
            secure_desktop,
            feeds,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_sources_with_context(
        m: Mode,
        executable: &std::path::Path,
        sources: &[&DesktopSource],
        deadline: Option<Instant>,
        wake_idle_desktop: bool,
        secure_desktop: bool,
        feeds: Option<&Arc<crate::shared_capture::CaptureFeeds>>,
        target_ctx: Option<&CaptureTargetContext>,
    ) -> Result<Self> {
        let vendor = crate::codec::hardware_frames(
            m.encoder, m.codec, m.main10, m.chroma444, m.encoder_options,
        );
        let has_native = sources
            .iter()
            .any(|s| matches!(s, DesktopSource::Native { .. }));
        let cross_vendor_hybrid = target_ctx
            .is_some_and(|ctx| capture_vendor_mismatch(m.encoder, &ctx.adapter_name));
        'source: for (source_idx, &capture_source) in sources.iter().enumerate() {
            let later_gdi = if secure_desktop {
                sources[source_idx + 1..]
                    .iter()
                    .position(|s| matches!(s, DesktopSource::Gdi { .. }))
            } else {
                None
            };
            let deadline = match (deadline, later_gdi) {
                (Some(end), Some(n)) => Some(before_gdi_deadline(Instant::now(), end, n + 1)),
                (end, _) => end,
            };
            // A live display change must preserve the client's confirmed encoder mode,
            // except when falling back to GDI on a protected/secure desktop or when no
            // Native source is available on the active display adapter.
            if requires_native_capture(m.adaptive, has_native, cross_vendor_hybrid)
                && !matches!(capture_source, DesktopSource::Native { .. })
                && !(secure_desktop && matches!(capture_source, DesktopSource::Gdi { .. }))
            {
                continue;
            }
            let spawn_mode = if !matches!(capture_source, DesktopSource::Native { .. }) && m.adaptive {
                let mut non_adaptive = m;
                non_adaptive.adaptive = false;
                non_adaptive
            } else {
                m
            };
            let preferred = if cross_vendor_hybrid {
                None
            } else {
                match capture_source {
                    DesktopSource::Native { .. } => (!secure_desktop)
                        .then_some(feeds)
                        .flatten()
                        .map(EncoderInput::Shared),
                    DesktopSource::GraphicsCapture { .. } | DesktopSource::Duplication { .. } => {
                        vendor.map(EncoderInput::Hardware)
                    }
                    DesktopSource::Gdi { .. } => None,
                }
            };
            let start_timeout = capture_start_timeout(m.encoder);
            let has_later_source = source_idx + 1 < sources.len();
            let is_native_hw = matches!(capture_source, DesktopSource::Native { .. })
                && matches!(m.encoder, Backend::QuickSync | Backend::Nvenc | Backend::AmdVce);
            let max_attempts = if has_later_source && !matches!(capture_source, DesktopSource::Gdi { .. }) {
                if later_gdi.is_some() {
                    1
                } else if secure_desktop {
                    3
                } else if matches!(capture_source, DesktopSource::Native { .. }) && !is_native_hw {
                    3
                } else {
                    1
                }
            } else {
                1
            };
            for attempt in 0..max_attempts {
                if attempt > 0 {
                    let min_remaining = if secure_desktop {
                        Duration::from_millis(2000)
                    } else {
                        Duration::from_millis(1200)
                    };
                    if deadline.is_some_and(|end| end.saturating_duration_since(Instant::now()) <= min_remaining) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(if secure_desktop { 200 } else { 150 }));
                }
                for input in preferred.clone().into_iter().chain([EncoderInput::Standard]) {
                    let mut mode_variants = vec![spawn_mode];
                    // Mirror probe_ffmpeg's AMF #410 fallback: if h264_amf fails with
                    // default ultralowlatency, retry once with lowlatency.
                    if spawn_mode.encoder == Backend::AmdVce
                        && spawn_mode.codec == Codec::Avc
                        && !matches!(capture_source, DesktopSource::Native { .. })
                        && spawn_mode.encoder_options.amf.usage.unwrap_or("ultralowlatency")
                            == "ultralowlatency"
                    {
                        let mut fallback_mode = spawn_mode;
                        fallback_mode.encoder_options.amf.usage = Some("lowlatency");
                        mode_variants.push(fallback_mode);
                    }
                    for variant_mode in mode_variants {
                        if deadline.is_some_and(|end| Instant::now() >= end) {
                            if later_gdi.is_some() {
                                continue 'source;
                            }
                            if let Some(ctx) = target_ctx {
                                anyhow::bail!("capture request expired ({})", ctx.format_log());
                            }
                            anyhow::bail!("capture request expired");
                        }
                        let mut capture = match Self::spawn(
                            variant_mode,
                            executable,
                            capture_source,
                            wake_idle_desktop,
                            secure_desktop,
                            input,
                            deadline,
                        ) {
                            Ok(capture) => capture,
                            Err(error) => {
                                eprintln!("Starting desktop encoder: {error}");
                                continue;
                            }
                        };
                        let timeout = deadline.map_or(start_timeout, |end| {
                            let remaining = end.saturating_duration_since(Instant::now());
                            let per_source = if has_later_source {
                                let cap = if is_native_hw {
                                    start_timeout
                                } else {
                                    Duration::from_millis(2200)
                                };
                                remaining
                                    .saturating_sub(Duration::from_millis(1200))
                                    .max(Duration::from_millis(800))
                                    .min(cap)
                            } else {
                                start_timeout
                            };
                            // Leave time to open the same source with standard/raw input if
                            // shared GPU or hardware frames time out on hybrid dual-GPU laptops.
                            per_source.min(match input {
                                EncoderInput::Hardware(_) => remaining / 2,
                                EncoderInput::Shared(_) => {
                                    (remaining / 2).min(Duration::from_secs(3))
                                }
                                EncoderInput::Standard => remaining,
                            })
                        });
                        if let Ok(frame) = capture.frames.recv_timeout(timeout) {
                            capture.first = Some(frame);
                            eprintln!(
                                "Video encoder selected: {} {} {}x{}@{}fps",
                                m.encoder.name(),
                                m.codec.format(),
                                m.width,
                                m.height,
                                m.fps
                            );
                            let color = capture_source.color(m);
                            eprintln!(
                                "Video capture route: {} ({}) / {:?}, {}-bit, {} range",
                                capture_source.route(),
                                if matches!(input, EncoderInput::Shared(_)) {
                                    "shared GPU"
                                } else if matches!(capture_source, DesktopSource::Native { .. }) {
                                    "local GPU"
                                } else {
                                    "raw capture"
                                },
                                color.standard,
                                color.bit_depth,
                                if color.full_range { "full" } else { "limited" },
                            );
                            if let Some(hardware) = capture.hardware {
                                eprintln!("FFmpeg hardware frame input: {hardware:?}");
                            }
                            return Ok(capture);
                        }
                        match target_ctx {
                            Some(ctx) => eprintln!(
                                "Desktop capture timed out waiting for first frame: route={} encoder={} timeout_ms={} {}",
                                capture_source.route(),
                                m.encoder.name(),
                                timeout.as_millis(),
                                ctx.format_log()
                            ),
                            None => eprintln!(
                                "Desktop capture timed out waiting for first frame: route={} encoder={} timeout_ms={}",
                                capture_source.route(),
                                m.encoder.name(),
                                timeout.as_millis()
                            ),
                        }
                    }
                }
            }
        }
        anyhow::bail!(
            "Windows screen capture could not start {} encoding",
            m.codec.format()
        )
    }

    pub(super) fn spawn(
        m: Mode,
        executable: &std::path::Path,
        source: &DesktopSource,
        wake_idle_desktop: bool,
        secure_desktop: bool,
        input: EncoderInput<'_>,
        deadline: Option<Instant>,
    ) -> Result<Self> {
        let cursor_visible = cursor::visible();
        if let DesktopSource::Native {
            method,
            index,
            monitor,
        } = source
        {
            ensure!(
                matches!(m.encoder, Backend::Nvenc | Backend::AmdVce | Backend::QuickSync),
                "native capture requires NVENC, AMF, or QuickSync"
            );
            let helper = executable.with_file_name("piulink-dxgi-sdr.exe");
            let shared = if let EncoderInput::Shared(registry) = input {
                let output = crate::shared_capture::Output { method, index: *index, monitor: *monitor };
                let start_limit = Instant::now() + CAPTURE_START_TIMEOUT;
                let deadline = deadline.map_or(start_limit, |end| end.min(start_limit));
                let publisher =
                    registry.acquire(&helper, output, cursor_visible, wake_idle_desktop, deadline)?;
                Some(NativeFeed { registry: registry.clone(), publisher })
            } else {
                None
            };
            let format = match m.codec {
                Codec::Avc => "0",
                Codec::Hevc => "1",
                Codec::Av1 => "2",
            };
            let mut args = vec![
                match m.encoder {
                    Backend::AmdVce => "--amf".to_owned(),
                    Backend::QuickSync => "--qsv".to_owned(),
                    _ => "--nvenc".to_owned(),
                },
                (*method).to_owned(),
                index.to_string(),
                monitor.to_string(),
                m.width.to_string(),
                m.height.to_string(),
                m.rate.to_string(),
                m.csc.to_string(),
                format.to_owned(),
                m.bitrate_kbps.to_string(),
                m.reference_limit.to_string(),
            ];
            if m.main10 {
                args.push("--main10".into());
            }
            if m.chroma444 {
                args.push("--444".into());
            }
            if m.adaptive {
                args.push("--adaptive".into());
            }
            let env = [
                ("PIULINK_CAPTURE_CURSOR", if cursor_visible { "1" } else { "0" }),
                ("PIULINK_CAPTURE_WAKE", if wake_idle_desktop { "1" } else { "0" }),
                (
                    "PIULINK_NVENC_REALTIME_HAGS",
                    if m.encoder_options.nvenc_realtime_hags { "1" } else { "0" },
                ),
            ];
            let child = spawn_dxgi_sdr_helper(
                &helper,
                &args,
                &env,
                secure_desktop,
                shared.as_ref().map(|s| s.publisher.token()),
                (m.encoder == Backend::Nvenc).then_some(m.encoder_options.nvenc),
                (m.encoder == Backend::AmdVce).then_some(m.encoder_options.amf),
                (m.encoder == Backend::QuickSync).then_some(m.encoder_options),
            )?;
            let mut capture = Self::launch_child(child, m, source, None, cursor_visible, secure_desktop)?;
            capture.shared = shared;
            return Ok(capture);
        }
        let color = source.color(m);
        let metadata = color.codec();
        let range = if color.full_range { "pc" } else { "tv" };
        let matrix = swscale_color_matrix(metadata.swscale);
        let mut command = Command::new(crate::codec::ffmpeg_for_backend(executable, m.encoder));
        command.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
        if let EncoderInput::Hardware(vendor) = input {
            vendor.device(&mut command);
        }
        let desktop = source.input(
            &mut command,
            m,
            executable,
            &metadata,
            cursor_visible,
            wake_idle_desktop,
            secure_desktop,
        )?;
        command.args([
            "-an",
            "-fps_mode",
            "passthrough",
            "-enc_time_base",
            "1:90000",
        ]);
        if let EncoderInput::Hardware(vendor) = input {
            vendor.upload(&mut command);
        } else if matches!(source, DesktopSource::Gdi { .. }) {
            let pix_fmt = crate::codec::pixel_format(m.main10, m.chroma444);
            let filter = gdi_filter_chain(m.width, m.height, range, matrix, pix_fmt);
            command.args(["-vf", &filter, "-pix_fmt", pix_fmt]);
        } else if m.encoder == Backend::Software && m.codec == Codec::Av1 {
            let format = crate::codec::pixel_format(m.main10, m.chroma444);
            command.args(["-pix_fmt", format]);
        }
        // Non-native FFmpeg encoders cannot insert on-demand IDRs without a full
        // process restart; use a 0.5s GOP (min 15 frames, capped at 1s for low fps)
        // to halve packet-loss recovery stalls without lengthening low-fps recovery.
        let ffmpeg_gop = (m.fps / 2).max(15).min(m.fps.max(1));
        command.args([
            "-color_range",
            &metadata.range.to_string(),
            "-colorspace",
            &metadata.matrix.to_string(),
            "-color_primaries",
            &metadata.primaries.to_string(),
            "-color_trc",
            &metadata.transfer.to_string(),
            "-g",
            &ffmpeg_gop.to_string(),
            "-b:v",
            &format!("{}k", m.bitrate_kbps),
            "-maxrate",
            &format!("{}k", m.bitrate_kbps),
        ]);
        ensure!(
            m.encoder.configure(
                &mut command,
                m.codec,
                m.width,
                m.height,
                m.bitrate_kbps,
                m.fps,
                m.reference_limit,
                m.encoder_options,
            ),
            "selected encoder does not support the requested codec"
        );
        command.args([
            "-map",
            "0:v:0",
            "-stats_mux_pre",
            "pipe:2",
            "-stats_mux_pre_fmt",
            "PLFRAME {size} {key} {pts} {tb}",
            "-flush_packets",
            "1",
            "-f",
            "data",
            "pipe:1",
        ]);
        let mut capture = Self::launch(command, m, source, Some(desktop), cursor_visible, secure_desktop)?;
        if let EncoderInput::Hardware(vendor) = input {
            capture.hardware = Some(vendor);
        }
        Ok(capture)
    }
    pub(super) fn launch(
        mut command: Command,
        m: Mode,
        source: &DesktopSource,
        desktop: Option<DesktopWorker>,
        cursor_visible: bool,
        secure_desktop: bool,
    ) -> Result<Self> {
        command.stderr(Stdio::piped()).stdout(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let child = CaptureChild::Local(command.spawn()?);
        Self::launch_child(child, m, source, desktop, cursor_visible, secure_desktop)
    }

    pub(super) fn launch_child(
        mut child: CaptureChild,
        m: Mode,
        source: &DesktopSource,
        desktop: Option<DesktopWorker>,
        cursor_visible: bool,
        secure_desktop: bool,
    ) -> Result<Self> {
        let mut output = child.take_stdout().context("capture pipe unavailable")?;
        let mut meta = BufReader::new(
            child
                .take_stderr()
                .context("capture metadata unavailable")?,
        );
        let queue_capacity = (m.fps as usize).div_ceil(16).clamp(2, 12);
        let (tx, frames) = crate::capture_queue::channel(queue_capacity);
        thread::spawn(move || {
            let max = 4092 * (m.packet - 16) - 8;
            loop {
                match EncodedFrame::read(&mut meta, &mut output, max) {
                    Ok(Some(frame)) => {
                        if !tx.push(frame) {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(error) => {
                        eprintln!("Reading encoded frame: {error}");
                        break;
                    }
                }
            }
        });
        Ok(Self {
            child,
            last_sent: None,
            rate_request: None,
            queued_rate_requests: VecDeque::new(),
            desktop,
            shared: None,
            hardware: None,
            cursor_visible,
            secure_desktop,
            source: source.to_owned(),
            output_id: None,
            hdr: None,
            frames,
            first: None,
            clock: None,
        })
    }
}

const NATIVE_IDR_COOLDOWN: Duration = Duration::from_millis(450);
const NATIVE_IDR_STORM_COOLDOWN: Duration = Duration::from_millis(1500);
const IDR_STORM_WINDOW: Duration = Duration::from_secs(4);
const IDR_RELIEF_RESTORE_IDLE: Duration = Duration::from_secs(12);
const IDR_RELIEF_FLOOR_KBPS: u32 = 800;
const IDR_QOS_CEILING_HOLD: Duration = Duration::from_secs(90);
const RFI_COOLDOWN: Duration = Duration::from_millis(100);
const MAX_PROCESS_RESTART_ATTEMPTS: u32 = 5;

fn encoder_supports_rfi(mode: Mode) -> bool {
    mode.encoder == Backend::Nvenc
}

// The FFmpeg subprocess cannot invalidate references or force a picture type
// on a queued frame. Race a fresh encoder's IDR against the active GOP. Keep
// sending the active stream until an independently decodable picture is ready.
#[derive(Default)]
pub(super) struct Refresh {
    pub(super) pending: Option<Capture>,
    pub(super) spawning: Option<mpsc::Receiver<Result<Capture>>>,
    pub(super) last_native_idr: Option<Instant>,
    pub(super) idr_storm_count: u32,
    pub(super) rfi_storm_count: u32,
    pub(super) pending_relief: bool,
    pub(super) relief_original_kbps: Option<u32>,
    pub(super) last_relief_step: Option<Instant>,
    pub(super) qos_ceiling_kbps: Option<u32>,
    pub(super) qos_ceiling_until: Option<Instant>,
    pub(super) tx_window_bytes: u64,
    pub(super) tx_window_started: Option<Instant>,
    pub(super) recent_tx_kbps: u32,
    pub(super) last_process_restart: Option<Instant>,
    pub(super) pending_started: Option<Instant>,
    #[cfg(test)]
    pub(super) attempted: Option<Instant>,
    pub(super) restart_attempts: u32,
    pub(super) range: Option<(i64, i64)>,
    pub(super) last_invalidation: Option<u32>,
    pub(super) last_rfi: Option<Instant>,
}
impl Refresh {
    pub(super) fn invalidate(&mut self, first: i64, last: i64) {
        self.range = Some(match self.range {
            Some((a, b)) if a <= b && first <= last => (a.min(first), b.max(last)),
            Some(_) => (1, 0),
            None => (first, last),
        });
    }

    pub(super) fn apply_range(&mut self, mode: Mode, active: &mut Capture) {
        let Some((first, last)) = self.range else {
            return;
        };
        if !encoder_supports_rfi(mode) {
            self.range = None;
            self.client_request(mode, active);
            return;
        }
        if active.native_rate() {
            if active.last_sent.is_some()
                && self.last_invalidation == active.last_sent.map(|p| p.wire)
            {
                return;
            }
            if self.last_rfi.is_some_and(|t| t.elapsed() < RFI_COOLDOWN) {
                return;
            }
        }
        self.range = None;
        if let Some((f, l)) = active.last_sent.and_then(|p| p.encoder_range(first, last)) {
            if let Some(pipe) = active.child.stdin_mut() {
                if writeln!(pipe, "invalidate {f} {l}").is_ok() {
                    if self
                        .last_rfi
                        .is_some_and(|t| t.elapsed() <= IDR_STORM_WINDOW)
                    {
                        self.rfi_storm_count = self.rfi_storm_count.saturating_add(1);
                        if self.rfi_storm_count >= 3 && mode.bitrate_kbps > IDR_RELIEF_FLOOR_KBPS {
                            self.pending_relief = true;
                        }
                    } else {
                        self.rfi_storm_count = 1;
                    }
                    self.last_invalidation = active.last_sent.map(|p| p.wire);
                    self.last_rfi = Some(Instant::now());
                    return;
                }
            }
        }
        self.client_request(mode, active);
    }
    pub(super) fn client_request(&mut self, mode: Mode, active: &mut Capture) {
        if !matches!(active.source, DesktopSource::Native { .. }) {
            // Non-native FFmpeg encoders already emit a natural IDR every 0.5s (-g).
            // Avoid respawning the capture+encoder process pair more than once per 5s
            // so transient packet loss or handoff jitter cannot trigger a respawn loop.
            if self.can_request_process_restart() {
                self.request(mode, active);
            }
        } else if self.can_request() {
            if self
                .last_native_idr
                .is_some_and(|t| t.elapsed() <= IDR_STORM_WINDOW)
            {
                self.idr_storm_count = self.idr_storm_count.saturating_add(1);
                if self.idr_storm_count >= 3 && mode.bitrate_kbps > IDR_RELIEF_FLOOR_KBPS {
                    self.pending_relief = true;
                }
            } else {
                self.idr_storm_count = 1;
            }
            if let Some(pipe) = active.child.stdin_mut() {
                self.request_native_idr(pipe);
            }
        }
    }
    pub(super) fn is_wan_idr_storm_active(&self) -> bool {
        if self.qos_ceiling_kbps.is_some()
            && self
                .qos_ceiling_until
                .is_none_or(|until| Instant::now() < until)
        {
            return true;
        }
        self.idr_storm_count >= 2
            && self
                .last_native_idr
                .is_some_and(|t| t.elapsed() <= IDR_STORM_WINDOW)
    }

    pub(super) fn observe_sent_frame(&mut self, bytes: usize) {
        let now = Instant::now();
        self.tx_window_bytes = self.tx_window_bytes.saturating_add(bytes as u64);
        match self.tx_window_started {
            None => self.tx_window_started = Some(now),
            Some(started) => {
                let elapsed_ms = now.saturating_duration_since(started).as_millis() as u64;
                if elapsed_ms >= 1_000 {
                    self.recent_tx_kbps =
                        ((self.tx_window_bytes.saturating_mul(8)) / elapsed_ms) as u32;
                    self.tx_window_bytes = 0;
                    self.tx_window_started = Some(now);
                }
            }
        }
    }
    pub(super) fn take_idr_storm_relief(&mut self, current_kbps: u32, wan_link: bool) -> Option<u32> {
        // If a client repeatedly requests IDRs within IDR_STORM_WINDOW on a WAN/P2P
        // link, the current bitrate is saturating the uplink/ISP UDP policer so
        // keyframes never complete. Temporarily step down bitrate until recovery
        // succeeds, remember the discovered QoS ceiling, and only probe back up
        // when the encoder is actually carrying active motion (never during static
        // idle desktop, which would re-arm a multi-Mbps burst on the next fast pan).
        if !wan_link {
            self.pending_relief = false;
            return None;
        }
        if self
            .qos_ceiling_until
            .is_some_and(|until| Instant::now() >= until)
        {
            self.qos_ceiling_kbps = None;
            self.qos_ceiling_until = None;
        }
        if self.pending_relief {
            self.pending_relief = false;
            if current_kbps > IDR_RELIEF_FLOOR_KBPS
                && self
                    .last_relief_step
                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(1200))
            {
                self.relief_original_kbps.get_or_insert(current_kbps);
                self.last_relief_step = Some(Instant::now());
                let mut next = ((u64::from(current_kbps) * 60) / 100)
                    .max(u64::from(IDR_RELIEF_FLOOR_KBPS)) as u32;
                if let Some(prev_ceiling) = self.qos_ceiling_kbps {
                    if prev_ceiling < next && current_kbps > prev_ceiling {
                        next = prev_ceiling.max(IDR_RELIEF_FLOOR_KBPS);
                    }
                }
                let ceiling = ((u64::from(next) * 125) / 100)
                    .max(u64::from(IDR_RELIEF_FLOOR_KBPS)) as u32;
                self.qos_ceiling_kbps = Some(
                    self.qos_ceiling_kbps
                        .map_or(ceiling, |prev| prev.min(ceiling)),
                );
                self.qos_ceiling_until = Some(Instant::now() + IDR_QOS_CEILING_HOLD);
                if next < current_kbps {
                    return Some(next);
                }
            }
        } else if let Some(original) = self.relief_original_kbps {
            let idle = self
                .last_native_idr
                .is_none_or(|t| t.elapsed() >= IDR_RELIEF_RESTORE_IDLE)
                && self
                    .last_rfi
                    .is_none_or(|t| t.elapsed() >= IDR_RELIEF_RESTORE_IDLE);
            let step_ready = self
                .last_relief_step
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(8));
            // Require active video demand (>= 55% of current budget) only while the
            // QoS ceiling hold window is still active, so static desktop keepalives
            // (~70 kbps) do not silently re-trigger the policer immediately after a
            // burst, yet the session can recover once the hold window expires instead
            // of staying permanently trapped at 800-1000 kbps.
            let carrying_video = self.qos_ceiling_kbps.is_none()
                || u64::from(self.recent_tx_kbps).saturating_mul(100)
                    >= u64::from(current_kbps) * 55;
            let effective_ceiling = self
                .qos_ceiling_kbps
                .map_or(original, |cap| original.min(cap));
            if idle && step_ready && carrying_video {
                self.idr_storm_count = 0;
                self.rfi_storm_count = 0;
                if current_kbps >= effective_ceiling {
                    if self.qos_ceiling_kbps.is_none() {
                        self.relief_original_kbps = None;
                    }
                } else {
                    self.last_relief_step = Some(Instant::now());
                    let next = ((u64::from(current_kbps) * 115) / 100)
                        .min(u64::from(effective_ceiling)) as u32;
                    if self.qos_ceiling_kbps.is_none() && next >= original {
                        self.relief_original_kbps = None;
                    }
                    if next > current_kbps {
                        return Some(next);
                    }
                }
            }
        }
        None
    }
    pub(super) fn request_native_idr(&mut self, pipe: &mut (impl Write + ?Sized)) {
        self.last_native_idr = Some(Instant::now());
        let _ = writeln!(pipe, "idr");
    }
    pub(super) fn recover_native_queue(
        &mut self,
        frames: &crate::capture_queue::Receiver,
        pipe: &mut (impl Write + ?Sized),
    ) {
        // After overflow the queue discards every interframe until an IDR arrives.
        // Request it once per gap. The native encoder already coalesces close IDRs.
        if frames.take_keyframe_request() {
            self.request_native_idr(pipe);
        }
    }
    pub(super) fn can_request(&self) -> bool {
        let in_storm = self.idr_storm_count >= 3
            && self
                .last_native_idr
                .is_some_and(|t| t.elapsed() <= IDR_STORM_WINDOW);
        let cooldown = if in_storm {
            NATIVE_IDR_STORM_COOLDOWN
        } else {
            NATIVE_IDR_COOLDOWN
        };
        self.pending.is_none()
            && self.spawning.is_none()
            && self.last_native_idr.is_none_or(|t| t.elapsed() >= cooldown)
    }
    pub(super) fn process_restart_cooldown(&self) -> Duration {
        match self.restart_attempts {
            0 | 1 => Duration::from_secs(5),
            2 => Duration::from_secs(10),
            3 => Duration::from_secs(20),
            _ => Duration::from_secs(30),
        }
    }
    pub(super) fn reset_restart_backoff(&mut self) {
        self.restart_attempts = 0;
    }
    pub(super) fn clear_pending(&mut self) {
        self.pending = None;
        self.pending_started = None;
        self.spawning = None;
    }
    pub(super) fn can_request_process_restart(&self) -> bool {
        self.pending.is_none()
            && self.spawning.is_none()
            && self.restart_attempts < MAX_PROCESS_RESTART_ATTEMPTS
            && self
                .last_process_restart
                .is_none_or(|t| t.elapsed() >= self.process_restart_cooldown())
    }
    pub(super) fn install_pending(&mut self, next: Capture) {
        next.frames.set_retain_keyframe(!next.native_rate());
        self.pending = Some(next);
        self.pending_started = Some(Instant::now());
    }

    pub(super) fn request(&mut self, mode: Mode, active: &Capture) {
        if !self.can_request_process_restart() {
            return;
        }
        self.last_process_restart = Some(Instant::now());
        self.restart_attempts = self.restart_attempts.saturating_add(1);
        let result = encoder_path().and_then(|exe| {
            let input = active
                .shared
                .as_ref()
                .map(|feed| EncoderInput::Shared(&feed.registry))
                .or_else(|| active.hardware.map(EncoderInput::Hardware))
                .unwrap_or_default();
            Capture::spawn(
                mode,
                &exe,
                &active.source,
                false,
                active.secure_desktop,
                input,
                None,
            )
        });
        // Update after Capture::spawn returns so a slow spawn followed by
        // CAPTURE_START_TIMEOUT cannot immediately re-trigger another spawn.
        self.last_process_restart = Some(Instant::now());
        match result {
            Ok(mut next) => {
                next.output_id = active.output_id.clone();
                next.hdr = active.hdr;
                self.install_pending(next);
            }
            Err(err) => eprintln!("Starting keyframe encoder: {err}"),
        }
    }

    pub(super) fn request_async(&mut self, mode: Mode, active: &Capture) {
        if !self.can_request_process_restart() {
            return;
        }
        self.last_process_restart = Some(Instant::now());
        self.restart_attempts = self.restart_attempts.saturating_add(1);
        let source = active.source.clone();
        let secure_desktop = active.secure_desktop;
        let output_id = active.output_id.clone();
        let hdr = active.hdr;
        let shared_registry = active.shared.as_ref().map(|feed| feed.registry.clone());
        let hardware = active.hardware;
        let (tx, rx) = mpsc::sync_channel(1);
        match thread::Builder::new()
            .name("capture-refresh-spawn".into())
            .spawn(move || {
                let result = encoder_path().and_then(|exe| {
                    let input = shared_registry
                        .as_ref()
                        .map(EncoderInput::Shared)
                        .or_else(|| hardware.map(EncoderInput::Hardware))
                        .unwrap_or_default();
                    let deadline = Some(Instant::now() + CAPTURE_START_TIMEOUT);
                    let mut next = Capture::spawn(
                        mode,
                        &exe,
                        &source,
                        false,
                        secure_desktop,
                        input,
                        deadline,
                    )?;
                    next.output_id = output_id;
                    next.hdr = hdr;
                    Ok(next)
                });
                let _ = tx.send(result);
            }) {
            Ok(_) => self.spawning = Some(rx),
            Err(err) => {
                self.last_process_restart = Some(Instant::now());
                eprintln!("Starting keyframe encoder worker: {err}");
            }
        }
    }

    pub(super) fn poll(&mut self, active: &mut Capture) {
        if let Some(rx) = self.spawning.take() {
            match rx.try_recv() {
                Ok(Ok(next)) => {
                    self.last_process_restart = Some(Instant::now());
                    self.install_pending(next);
                }
                Ok(Err(err)) => {
                    self.last_process_restart = Some(Instant::now());
                    eprintln!("Starting keyframe encoder: {err}");
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.spawning = Some(rx);
                    return;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.last_process_restart = Some(Instant::now());
                }
            }
        }
        let Some(next) = self.pending.as_mut() else {
            return;
        };
        match next.frames.try_recv() {
            Ok(au) if au.key => {
                next.frames.set_retain_keyframe(false);
                #[cfg(windows)]
                next.frames.set_wake(active.frames.wake());
                next.first = Some(au);
                std::mem::swap(active, next);
            }
            Ok(_) | Err(mpsc::TryRecvError::Empty) => {
                if next.native_rate() {
                    if next.frames.take_keyframe_request() {
                        if let Some(pipe) = next.child.stdin_mut() {
                            let _ = writeln!(pipe, "idr");
                        }
                    }
                } else if let Some(au) = next.frames.take_retained_keyframe() {
                    next.frames.set_retain_keyframe(false);
                    next.first = Some(au);
                    std::mem::swap(active, next);
                    self.pending.take();
                    self.pending_started = None;
                    return;
                }
                #[cfg(test)]
                let started = self.pending_started.or(self.attempted);
                #[cfg(not(test))]
                let started = self.pending_started;
                if started.is_some_and(|t| t.elapsed() < CAPTURE_START_TIMEOUT) {
                    return;
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => {}
        }
        self.pending.take();
        self.pending_started = None;
    }
}

fn swscale_color_matrix(swscale: u8) -> &'static str {
    match swscale {
        9 => "bt2020nc",
        1 => "bt709",
        _ => "smpte170m",
    }
}

fn gdi_filter_chain(
    width: u32,
    height: u32,
    range: &str,
    matrix: &str,
    pix_fmt: &str,
) -> String {
    format!(
        "scale={width}:{height}:flags=fast_bilinear:force_original_aspect_ratio=decrease:force_divisible_by=2:out_range={range}:out_color_matrix={matrix},format={pix_fmt},pad={width}:{height}:trunc((ow-iw)/4)*2:trunc((oh-ih)/4)*2,setsar=1",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swscale_matrix_maps_bt2020_bt709_and_bt601() {
        assert_eq!(swscale_color_matrix(9), "bt2020nc");
        assert_eq!(swscale_color_matrix(1), "bt709");
        assert_eq!(swscale_color_matrix(5), "smpte170m");
    }

    #[test]
    fn gdi_filter_chain_uses_even_pad_offsets_and_bt2020_matrix() {
        let filter = gdi_filter_chain(1920, 1080, "tv", swscale_color_matrix(9), "yuv420p");
        assert!(filter.contains("out_color_matrix=bt2020nc"));
        assert!(filter.contains("pad=1920:1080:trunc((ow-iw)/4)*2:trunc((oh-ih)/4)*2"));
    }

    #[test]
    fn native_idr_does_not_collide_with_process_restart_cooldown() {
        let mut refresh = Refresh::default();
        let mut pipe = Vec::new();
        refresh.request_native_idr(&mut pipe);
        assert_eq!(pipe, b"idr\n");
        assert!(refresh.last_native_idr.is_some());
        assert!(refresh.last_process_restart.is_none());
        assert!(refresh.pending_started.is_none());
        assert!(!refresh.can_request());
        assert!(refresh.can_request_process_restart());

        refresh.last_process_restart = Some(Instant::now());
        refresh.restart_attempts = 1;
        assert!(!refresh.can_request_process_restart());
        assert_eq!(refresh.process_restart_cooldown(), Duration::from_secs(5));
        refresh.restart_attempts = 2;
        assert_eq!(refresh.process_restart_cooldown(), Duration::from_secs(10));
        refresh.restart_attempts = 3;
        assert_eq!(refresh.process_restart_cooldown(), Duration::from_secs(20));
        refresh.restart_attempts = 4;
        assert_eq!(refresh.process_restart_cooldown(), Duration::from_secs(30));

        // Consecutive failure ceiling trips even after cooldown expires.
        refresh.last_process_restart = Some(Instant::now() - Duration::from_secs(60));
        assert!(refresh.can_request_process_restart());
        refresh.restart_attempts = MAX_PROCESS_RESTART_ATTEMPTS;
        assert!(!refresh.can_request_process_restart());

        // Resetting backoff restores eligibility once cooldown has elapsed.
        refresh.reset_restart_backoff();
        assert_eq!(refresh.restart_attempts, 0);
        assert!(refresh.can_request_process_restart());

        // Backoff reset must not erase an active cooldown window.
        refresh.last_process_restart = Some(Instant::now());
        assert!(!refresh.can_request_process_restart());
    }

    #[test]
    fn apply_range_throttles_rfi_on_nvenc_and_falls_back_to_idr_cooldown_on_amf() {
        use super::super::{
            source::{CaptureChild, MockPipe},
            TEST_STEREO_SDP,
        };
        use std::sync::Mutex;

        let make_native_capture = || {
            let buf = Arc::new(Mutex::new(Vec::new()));
            let (_tx, frames) = crate::capture_queue::channel(2);
            let mut capture = Capture {
                child: CaptureChild::Mock(MockPipe(Arc::clone(&buf))),
                last_sent: None,
                rate_request: None,
                queued_rate_requests: VecDeque::new(),
                desktop: None,
                shared: None,
                hardware: None,
                cursor_visible: true,
                secure_desktop: false,
                source: DesktopSource::Native {
                    method: "wgc",
                    index: 0,
                    monitor: 0,
                },
                output_id: Some("DISPLAY-1".into()),
                hdr: None,
                first: None,
                clock: None,
                frames,
            };
            capture.record_sent(Some(10), 11);
            (capture, buf)
        };

        // NVENC: first RFI writes `invalidate`, subsequent RFIs within RFI_COOLDOWN are coalesced/throttled.
        let mut nvenc_mode = Mode::from_sdp(TEST_STEREO_SDP, None, None).unwrap();
        nvenc_mode.encoder = Backend::Nvenc;
        let (mut nvenc_cap, nvenc_pipe) = make_native_capture();
        let mut refresh = Refresh::default();
        refresh.invalidate(10, 10);
        refresh.apply_range(nvenc_mode, &mut nvenc_cap);
        assert_eq!(*nvenc_pipe.lock().unwrap(), b"invalidate 10 10\n");
        assert!(refresh.last_rfi.is_some());

        // Advance wire frame and send another RFI immediately within 100ms cooldown.
        nvenc_cap.record_sent(Some(11), 12);
        refresh.invalidate(11, 11);
        refresh.apply_range(nvenc_mode, &mut nvenc_cap);
        // Must stay throttled and retain the pending range for coalescing.
        assert_eq!(*nvenc_pipe.lock().unwrap(), b"invalidate 10 10\n");
        assert_eq!(refresh.range, Some((11, 11)));

        // Once RFI_COOLDOWN expires, the coalesced range is flushed.
        refresh.last_rfi = Some(Instant::now() - RFI_COOLDOWN - Duration::from_millis(1));
        refresh.invalidate(12, 12);
        nvenc_cap.record_sent(Some(12), 13);
        refresh.apply_range(nvenc_mode, &mut nvenc_cap);
        assert_eq!(
            *nvenc_pipe.lock().unwrap(),
            b"invalidate 10 10\ninvalidate 11 12\n"
        );

        // AMF: does not support RFI; must route to native IDR with 300ms cooldown (never `invalidate`).
        let mut amf_mode = nvenc_mode;
        amf_mode.encoder = Backend::AmdVce;
        let (mut amf_cap, amf_pipe) = make_native_capture();
        let mut amf_refresh = Refresh::default();
        amf_refresh.invalidate(10, 10);
        amf_refresh.apply_range(amf_mode, &mut amf_cap);
        assert_eq!(*amf_pipe.lock().unwrap(), b"idr\n");
        assert!(amf_refresh.last_native_idr.is_some());

        // Subsequent RFIs within 300ms native IDR cooldown are dropped, preventing ~12.5 IDR/s.
        amf_cap.record_sent(Some(11), 12);
        amf_refresh.invalidate(11, 11);
        amf_refresh.apply_range(amf_mode, &mut amf_cap);
        assert_eq!(*amf_pipe.lock().unwrap(), b"idr\n");
    }

    #[test]
    fn async_spawn_blocks_reentry_and_installs_pending_on_poll() {
        use super::super::source::{CaptureChild, MockPipe};
        use std::sync::Mutex;

        let make_capture = |frames| Capture {
            child: CaptureChild::Mock(MockPipe(Arc::new(Mutex::new(Vec::new())))),
            last_sent: None,
            rate_request: None,
            queued_rate_requests: VecDeque::new(),
            desktop: None,
            shared: None,
            hardware: None,
            cursor_visible: true,
            secure_desktop: false,
            source: DesktopSource::Native {
                method: "wgc",
                index: 0,
                monitor: 0,
            },
            output_id: Some("DISPLAY-1".into()),
            hdr: None,
            first: None,
            clock: None,
            frames,
        };

        let (_active_tx, active_rx) = crate::capture_queue::channel(2);
        let mut active = make_capture(active_rx);
        let (_cand_tx, cand_rx) = crate::capture_queue::channel(2);
        let candidate = make_capture(cand_rx);

        let (tx, rx) = mpsc::sync_channel(1);
        let mut refresh = Refresh {
            spawning: Some(rx),
            ..Refresh::default()
        };
        assert!(!refresh.can_request());
        assert!(!refresh.can_request_process_restart());

        // Still spawning -> poll leaves spawning intact.
        refresh.poll(&mut active);
        assert!(refresh.spawning.is_some());
        assert!(refresh.pending.is_none());

        // Spawn finishes -> poll installs pending and updates timestamps.
        tx.send(Ok(candidate)).unwrap();
        refresh.poll(&mut active);
        assert!(refresh.spawning.is_none());
        assert!(refresh.pending.is_some());
        assert!(refresh.pending_started.is_some());
        assert!(refresh.last_process_restart.is_some());

        // clear_pending clears all pending state.
        refresh.clear_pending();
        assert!(refresh.pending.is_none());
        assert!(refresh.pending_started.is_none());
        assert!(refresh.spawning.is_none());
    }

    #[test]
    fn idr_storm_relief_steps_down_gradually_and_ignores_two_isolated_idrs() {
        use super::super::{
            source::{CaptureChild, MockPipe},
            TEST_STEREO_SDP,
        };
        use std::sync::Mutex;

        let mut mode = Mode::from_sdp(TEST_STEREO_SDP, None, None).unwrap();
        mode.encoder = Backend::AmdVce;
        mode.bitrate_kbps = 35_000;

        let buf = Arc::new(Mutex::new(Vec::new()));
        let (_tx, frames) = crate::capture_queue::channel(2);
        let mut capture = Capture {
            child: CaptureChild::Mock(MockPipe(Arc::clone(&buf))),
            last_sent: None,
            rate_request: None,
            queued_rate_requests: VecDeque::new(),
            desktop: None,
            shared: None,
            hardware: None,
            cursor_visible: true,
            secure_desktop: false,
            source: DesktopSource::Native {
                method: "wgc",
                index: 0,
                monitor: 0,
            },
            output_id: Some("DISPLAY-1".into()),
            hdr: None,
            first: None,
            clock: None,
            frames,
        };

        let mut refresh = Refresh::default();
        // 1st and 2nd IDRs within IDR_STORM_WINDOW must NOT slam bitrate down.
        refresh.client_request(mode, &mut capture);
        assert_eq!(refresh.take_idr_storm_relief(35_000, true), None);
        refresh.last_native_idr = Some(Instant::now() - NATIVE_IDR_COOLDOWN - Duration::from_millis(5));
        refresh.client_request(mode, &mut capture);
        assert_eq!(refresh.take_idr_storm_relief(35_000, true), None);

        // 3rd IDR (after storm cooldown) triggers a gradual 60% step (35 -> 21 Mbps), NOT a cliff drop to 4 Mbps.
        refresh.last_native_idr =
            Some(Instant::now() - NATIVE_IDR_STORM_COOLDOWN - Duration::from_millis(5));
        refresh.client_request(mode, &mut capture);
        assert_eq!(refresh.take_idr_storm_relief(35_000, true), Some(21_000));
        assert_eq!(refresh.qos_ceiling_kbps, Some(26_250));

        // LAN links (wan_link == false) ignore pending relief completely.
        refresh.pending_relief = true;
        refresh.last_relief_step = Some(Instant::now() - Duration::from_secs(2));
        assert_eq!(refresh.take_idr_storm_relief(21_000, false), None);

        // Persistent storm on a truly rate-limited WAN link still converges downward.
        let mut rate = 21_000;
        for _ in 0..8 {
            refresh.pending_relief = true;
            refresh.last_relief_step = Some(Instant::now() - Duration::from_secs(2));
            if let Some(next) = refresh.take_idr_storm_relief(rate, true) {
                assert!(next < rate);
                rate = next;
            }
        }
        assert_eq!(rate, IDR_RELIEF_FLOOR_KBPS);
        assert!(refresh.is_wan_idr_storm_active());
    }

    #[test]
    fn capture_target_context_formats_display_adapter_and_resolution() {
        let ctx = CaptureTargetContext {
            output_index: 1,
            display_name: r"\\.\DISPLAY2".to_string(),
            adapter_name: "NVIDIA GeForce RTX 4060".to_string(),
            width: 2560,
            height: 1600,
            hz: 60,
        };
        assert_eq!(
            ctx.format_log(),
            r#"output=1 display=\\.\DISPLAY2 adapter="NVIDIA GeForce RTX 4060" mode=2560x1600@60Hz"#
        );

        let ctx_no_hz = CaptureTargetContext {
            output_index: 0,
            display_name: String::new(),
            adapter_name: String::new(),
            width: 1920,
            height: 1080,
            hz: 0,
        };
        assert_eq!(
            ctx_no_hz.format_log(),
            r#"output=0 display=<unknown> adapter="<unknown>" mode=1920x1080"#
        );
    }

    #[test]
    fn concurrent_idr_storm_relief_and_client_rate_change_serialize_without_mismatch() {
        use super::super::{
            source::{CaptureChild, MockPipe},
            TEST_STEREO_SDP,
        };
        use std::sync::Mutex;

        let mut mode = Mode::from_sdp(TEST_STEREO_SDP, None, None).unwrap();
        mode.encoder = Backend::Nvenc;
        mode.bitrate_kbps = 30_000;

        let pipe_buf = Arc::new(Mutex::new(Vec::new()));
        let (_tx, frames) = crate::capture_queue::channel(2);
        let mut capture = Capture {
            child: CaptureChild::Mock(MockPipe(Arc::clone(&pipe_buf))),
            last_sent: None,
            rate_request: None,
            queued_rate_requests: VecDeque::new(),
            desktop: None,
            shared: None,
            hardware: None,
            cursor_visible: true,
            secure_desktop: false,
            source: DesktopSource::Native {
                method: "wgc",
                index: 0,
                monitor: 0,
            },
            output_id: Some("DISPLAY-1".into()),
            hdr: None,
            first: None,
            clock: None,
            frames,
        };

        // 1. Automated WAN IDR-storm relief issues `rate 18000`.
        let (relief_tx, relief_rx) = mpsc::channel();
        capture.request_rate(RateRequest::Manual(18_000), relief_tx);
        assert_eq!(*pipe_buf.lock().unwrap(), b"rate 18000\n");

        // 2. Before `PLRATE 18000` arrives, client sends live bitrate change `rate 12000` + `adaptive 1`.
        let (client_rate_tx, client_rate_rx) = mpsc::channel();
        capture.request_rate(RateRequest::Manual(12_000), client_rate_tx);
        let (client_adapt_tx, client_adapt_rx) = mpsc::channel();
        capture.request_rate(RateRequest::Adaptive(true), client_adapt_tx);

        // Second and third requests must stay queued until the first PLRATE ack arrives.
        assert_eq!(*pipe_buf.lock().unwrap(), b"rate 18000\n");
        assert_eq!(capture.queued_rate_requests.len(), 2);

        // 3. `PLRATE 18000` arrives -> matches active relief request, updates mode, and dispatches `rate 12000`.
        capture
            .rate_applied((RateRequest::Manual(18_000), 18_000), &mut mode)
            .expect("relief ack must not fail with mismatched NVENC rate reply");
        assert!(relief_rx.try_recv().unwrap().unwrap());
        assert_eq!(mode.bitrate_kbps, 18_000);
        assert_eq!(*pipe_buf.lock().unwrap(), b"rate 18000\nrate 12000\n");
        assert_eq!(capture.queued_rate_requests.len(), 1);

        // 4. `PLRATE 12000` arrives -> matches client Manual(12000) and dispatches `adaptive 1`.
        capture
            .rate_applied((RateRequest::Manual(12_000), 12_000), &mut mode)
            .expect("client rate ack must succeed");
        assert!(client_rate_rx.try_recv().unwrap().unwrap());
        assert_eq!(mode.bitrate_kbps, 12_000);
        assert_eq!(
            *pipe_buf.lock().unwrap(),
            b"rate 18000\nrate 12000\nadaptive 1\n"
        );

        // 5. `PLADAPT 1` arrives -> confirmed() == 2 -> matches Adaptive(true) and drains queue.
        capture
            .rate_applied(
                (RateRequest::Adaptive(true), RateRequest::Adaptive(true).confirmed()),
                &mut mode,
            )
            .expect("client adaptive ack must succeed");
        assert!(client_adapt_rx.try_recv().unwrap().unwrap());
        assert!(mode.adaptive);
        assert!(!capture.has_pending_rate_request());
    }
}
