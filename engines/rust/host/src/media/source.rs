use super::Mode;
use crate::{
    codec::vendor_frames::VendorFrames,
    colorspace::{Colorspace, WgcMode},
    encoder_policy::Backend,
};
use anyhow::{Context, Result};
use std::{
    io::{self, Read, Write},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};

#[derive(Clone)]
pub(super) enum DesktopSource {
    Native {
        method: &'static str,
        index: u32,
        monitor: usize,
    },
    GraphicsCapture {
        index: u32,
        monitor: usize,
        color: WgcMode,
    },
    Duplication {
        index: u32,
        monitor: usize,
        scrgb: bool,
        pq: bool,
    },
    Gdi {
        monitor: usize,
        name: [u16; 32],
    },
}

impl DesktopSource {
    pub(super) fn route(&self) -> &'static str {
        match self {
            Self::Native { method, .. } => method,
            Self::GraphicsCapture { color, .. } => color.method(),
            Self::Duplication { pq: true, .. } => "scrgb-pq",
            Self::Duplication { scrgb: true, .. } => "scrgb",
            Self::Duplication { .. } => "ddx",
            Self::Gdi { .. } => "gdi",
        }
    }

    pub(super) fn color(&self, mode: Mode) -> Colorspace {
        let pq = matches!(self.route(), "wgc-pq" | "scrgb-pq");
        Colorspace::from_client(mode.csc as i32, i32::from(mode.main10), pq)
    }

    pub(super) fn input(
        &self,
        command: &mut Command,
        mode: Mode,
        executable: &std::path::Path,
        metadata: &crate::colorspace::CodecColor,
        cursor_visible: bool,
        wake_idle_desktop: bool,
        secure_desktop: bool,
    ) -> Result<DesktopWorker> {
        let mut args: Vec<String> = Vec::new();
        let (format, width, height) = match self {
            Self::Native { .. } => anyhow::bail!("native NVENC owns its capture surface"),
            Self::GraphicsCapture { index, monitor, .. } | Self::Duplication { index, monitor, .. } => {
                args.extend([
                    index.to_string(),
                    mode.width.to_string(),
                    mode.height.to_string(),
                    mode.rate.to_string(),
                    mode.csc.to_string(),
                    monitor.to_string(),
                ]);
                match self {
                    Self::GraphicsCapture { color, .. } => {
                        args.push(format!("--{}", color.method()));
                    }
                    Self::Duplication { pq: true, .. } => { args.push("--scrgb-pq".into()); }
                    Self::Duplication { scrgb: false, .. } => { args.push("--bgra".into()); }
                    _ => {}
                }
                if mode.main10 {
                    args.push("--main10".into());
                }
                if mode.chroma444 {
                    args.push("--444".into());
                }
                (crate::codec::pixel_format(mode.main10, mode.chroma444), mode.width, mode.height)
            }
            Self::Gdi { monitor, name } => {
                let display =
                    crate::display::current_mode(name).context("capture output disappeared")?;
                args.extend([
                    "--gdi".to_owned(),
                    monitor.to_string(),
                    display.dmPelsWidth.to_string(),
                    display.dmPelsHeight.to_string(),
                    mode.rate.to_string(),
                ]);
                ("bgra", display.dmPelsWidth, display.dmPelsHeight)
            }
        };
        let env = [
            ("PIULINK_CAPTURE_CURSOR", if cursor_visible { "1" } else { "0" }),
            ("PIULINK_CAPTURE_WAKE", if wake_idle_desktop { "1" } else { "0" }),
            (
                "PIULINK_NVENC_REALTIME_HAGS",
                if mode.encoder_options.nvenc_realtime_hags { "1" } else { "0" },
            ),
        ];
        let mut worker = DesktopWorker(
            spawn_dxgi_sdr_helper(
                &executable.with_file_name("piulink-dxgi-sdr.exe"),
                &args,
                &env,
                secure_desktop,
                None,
                None,
                None,
                None,
            )
            .context("starting Rust desktop capture")?,
        );
        command.stdin(
            worker
                .0
                .take_stdout_stdio()
                .context("missing desktop pixel pipe")?,
        );
        // B415-01: Drain the raw capture helper's piped stderr so diagnostic log bursts
        // can never fill the 64 KiB Windows anonymous pipe and stall frame production.
        if let Some(mut helper_stderr) = worker.0.take_stderr() {
            let _ = std::thread::Builder::new()
                .name("piulink-capture-stderr-drain".into())
                .spawn(move || {
                    let mut sink = io::sink();
                    let _ = io::copy(&mut helper_stderr, &mut sink);
                });
        }
        command.args([
            "-f",
            "rawvideo",
            "-pixel_format",
            format,
            "-video_size",
            &format!("{width}x{height}"),
            "-framerate",
            &mode.rate.to_string(),
        ]);
        if format != "bgra" {
            // The encoder needs explicit metadata on the raw YUV input.
            command.args([
                "-color_range",
                &metadata.range.to_string(),
                "-colorspace",
                &metadata.matrix.to_string(),
                "-color_primaries",
                &metadata.primaries.to_string(),
                "-color_trc",
                &metadata.transfer.to_string(),
            ]);
        }
        command.args(["-i", "pipe:0"]);
        Ok(worker)
    }
}

pub(super) enum PipeRead {
    ChildOut(std::process::ChildStdout),
    ChildErr(std::process::ChildStderr),
    File(std::fs::File),
}

impl Read for PipeRead {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::ChildOut(out) => out.read(buf),
            Self::ChildErr(err) => err.read(buf),
            Self::File(file) => file.read(buf),
        }
    }
}

#[cfg(test)]
pub(super) struct MockPipe(pub(super) Arc<std::sync::Mutex<Vec<u8>>>);

#[cfg(test)]
impl Write for MockPipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) enum CaptureChild {
    Local(Child),
    Brokered(crate::secure_capture_client::BrokeredProcess),
    #[cfg(test)]
    Mock(MockPipe),
}

impl CaptureChild {
    #[allow(dead_code)]
    pub(super) fn id(&self) -> u32 {
        match self {
            Self::Local(child) => child.id(),
            Self::Brokered(brokered) => brokered.id(),
            #[cfg(test)]
            Self::Mock(_) => 0,
        }
    }

    pub(super) fn stdin_mut(&mut self) -> Option<&mut dyn Write> {
        match self {
            Self::Local(child) => child.stdin.as_mut().map(|pipe| pipe as &mut dyn Write),
            Self::Brokered(brokered) => brokered.stdin.as_mut().map(|pipe| pipe as &mut dyn Write),
            #[cfg(test)]
            Self::Mock(pipe) => Some(pipe as &mut dyn Write),
        }
    }

    pub(super) fn take_stdout(&mut self) -> Option<PipeRead> {
        match self {
            Self::Local(child) => child.stdout.take().map(PipeRead::ChildOut),
            Self::Brokered(brokered) => brokered.stdout.take().map(PipeRead::File),
            #[cfg(test)]
            Self::Mock(_) => None,
        }
    }

    pub(super) fn take_stderr(&mut self) -> Option<PipeRead> {
        match self {
            Self::Local(child) => child.stderr.take().map(PipeRead::ChildErr),
            Self::Brokered(brokered) => brokered.stderr.take().map(PipeRead::File),
            #[cfg(test)]
            Self::Mock(_) => None,
        }
    }

    pub(super) fn take_stdout_stdio(&mut self) -> Option<Stdio> {
        match self {
            Self::Local(child) => child.stdout.take().map(Stdio::from),
            Self::Brokered(brokered) => brokered.stdout.take().map(Stdio::from),
            #[cfg(test)]
            Self::Mock(_) => None,
        }
    }

    pub(super) fn kill(&mut self) -> io::Result<()> {
        match self {
            Self::Local(child) => child.kill(),
            Self::Brokered(brokered) => brokered.kill(),
            #[cfg(test)]
            Self::Mock(_) => Ok(()),
        }
    }

    pub(super) fn wait(&mut self) -> io::Result<()> {
        match self {
            Self::Local(child) => child.wait().map(|_| ()),
            Self::Brokered(brokered) => brokered.wait(),
            #[cfg(test)]
            Self::Mock(_) => Ok(()),
        }
    }

    pub(super) fn stop_gracefully(&mut self) {
        match self {
            Self::Local(child) => crate::shared_capture::stop_worker(child),
            Self::Brokered(brokered) => {
                let _ = brokered.kill();
                let _ = brokered.wait();
            }
            #[cfg(test)]
            Self::Mock(_) => {}
        }
    }
}

pub(crate) fn session_locked() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::RemoteDesktop::{
            WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW,
            WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK,
        };
        let mut buffer = std::ptr::null_mut();
        let mut bytes = 0u32;
        if WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut bytes,
        ) == 0
            || buffer.is_null()
        {
            return false;
        }
        let locked = if (bytes as usize) >= std::mem::size_of::<WTSINFOEXW>() {
            let info = &*(buffer as *const WTSINFOEXW);
            info.Level == 1 && info.Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK as i32
        } else {
            false
        };
        WTSFreeMemory(buffer.cast());
        locked
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub(crate) fn secure_desktop_active() -> bool {
    #[cfg(windows)]
    unsafe {
        if session_locked() {
            return true;
        }
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_ACCESS_DENIED};
        use windows_sys::Win32::System::StationsAndDesktops::{
            CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_READOBJECTS,
            UOI_NAME,
        };
        let hdesk = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if hdesk.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        const MAX_DESKTOP_NAME_BYTES: u32 = 4096;
        let mut bytes = 0u32;
        GetUserObjectInformationW(hdesk, UOI_NAME, std::ptr::null_mut(), 0, &mut bytes);
        let mut is_winlogon = false;
        if bytes > 0 && bytes <= MAX_DESKTOP_NAME_BYTES {
            let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
            if GetUserObjectInformationW(
                hdesk,
                UOI_NAME,
                buf.as_mut_ptr().cast(),
                bytes,
                &mut bytes,
            ) != 0
            {
                let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                let name = String::from_utf16_lossy(&buf[..len]);
                is_winlogon = name.eq_ignore_ascii_case("Winlogon");
            }
        }
        CloseDesktop(hdesk);
        is_winlogon
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub(super) fn spawn_dxgi_sdr_helper(
    helper: &std::path::Path,
    args: &[String],
    env: &[(&str, &str)],
    secure_desktop: bool,
    feed_token: Option<&str>,
    nvenc_options: Option<crate::engine_config::NvencOptions>,
    amf_options: Option<crate::engine_config::AmfOptions>,
    qsv_options: Option<crate::engine_config::EncoderOptions>,
) -> Result<CaptureChild> {
    if secure_desktop
        && feed_token.is_none()
        && std::env::var_os("PIULINK_PROFILE_LOCALAPPDATA").is_none()
        && crate::secure_capture_client::configured()
    {
        let mut owned_env: Vec<(&str, String)> =
            env.iter().map(|(k, v)| (*k, (*v).to_owned())).collect();
        if let Some(opts) = nvenc_options {
            if let Some(preset) = opts.preset {
                owned_env.push(("PIULINK_CAPTURE_NVENC_PRESET", preset.to_string()));
            }
            if let Some(multipass) = opts.multipass {
                owned_env.push(("PIULINK_CAPTURE_NVENC_MULTIPASS", multipass.to_owned()));
            }
            if let Some(split) = opts.split {
                owned_env.push(("PIULINK_CAPTURE_NVENC_SPLIT", split.to_owned()));
            }
        }
        if let Some(opts) = amf_options {
            if let Some(usage) = opts.usage {
                owned_env.push(("PIULINK_CAPTURE_AMF_USAGE", usage.to_owned()));
            }
            if let Some(quality) = opts.quality {
                owned_env.push(("PIULINK_CAPTURE_AMF_QUALITY", quality.to_owned()));
            }
            if let Some(rate) = opts.rate {
                owned_env.push(("PIULINK_CAPTURE_AMF_RATE", rate.to_owned()));
            }
            if let Some(coder) = opts.coder {
                owned_env.push(("PIULINK_CAPTURE_AMF_CODER", coder.to_owned()));
            }
            if let Some(preanalysis) = opts.preanalysis {
                owned_env.push(("PIULINK_CAPTURE_AMF_PREANALYSIS", if preanalysis { "1" } else { "0" }.to_owned()));
            }
            if let Some(vbaq) = opts.vbaq {
                owned_env.push(("PIULINK_CAPTURE_AMF_VBAQ", if vbaq { "1" } else { "0" }.to_owned()));
            }
            if let Some(enforce_hrd) = opts.enforce_hrd {
                owned_env.push(("PIULINK_CAPTURE_AMF_ENFORCE_HRD", if enforce_hrd { "1" } else { "0" }.to_owned()));
            }
            if let Some(max_au) = opts.max_au_size {
                owned_env.push(("PIULINK_CAPTURE_AMF_MAX_AU_SIZE", max_au.to_string()));
            }
        }
        if let Some(opts) = qsv_options {
            if let Some(preset) = opts.qsv_preset {
                owned_env.push(("PIULINK_CAPTURE_QSV_PRESET", preset.to_owned()));
            }
            if let Some(low_power) = opts.qsv_low_power {
                owned_env.push(("PIULINK_CAPTURE_QSV_LOW_POWER", if low_power { "1" } else { "0" }.to_owned()));
            }
            if let Some(cavlc) = opts.qsv_cavlc {
                owned_env.push(("PIULINK_CAPTURE_QSV_CAVLC", if cavlc { "1" } else { "0" }.to_owned()));
            }
        }
        let borrowed: Vec<(&str, &str)> =
            owned_env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        return Ok(CaptureChild::Brokered(
            crate::secure_capture_client::spawn(args, &borrowed)?,
        ));
    }

    use std::os::windows::process::CommandExt;
    let mut command = Command::new(helper);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x08000000);
    command.env_remove("PIULINK_CAPTURE_FEED");
    for (k, v) in env {
        command.env(k, v);
    }
    if let Some(token) = feed_token {
        command.env("PIULINK_CAPTURE_FEED", token);
    }
    if let Some(opts) = nvenc_options {
        crate::codec::configure_nvenc_worker(&mut command, opts);
    }
    if let Some(opts) = amf_options {
        crate::codec::configure_amf_worker(&mut command, opts);
    }
    if let Some(opts) = qsv_options {
        crate::codec::configure_qsv_worker(&mut command, opts);
    }
    Ok(CaptureChild::Local(command.spawn()?))
}

pub(super) struct DesktopWorker(pub(super) CaptureChild);
impl Drop for DesktopWorker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) const CAPTURE_START_TIMEOUT: Duration = Duration::from_secs(3);

/// Hardware encoders (QuickSync `libvpl` on Iris Xe, NVENC/AMF on hybrid dual-GPU laptops)
/// can take 2-5 s to initialize and emit the first frame; avoid killing them at 2.2 s.
pub(super) fn capture_start_timeout(encoder: Backend) -> Duration {
    match encoder {
        Backend::QuickSync | Backend::Nvenc | Backend::AmdVce => Duration::from_secs(6),
        _ => CAPTURE_START_TIMEOUT,
    }
}

pub(super) struct NativeFeed {
    pub(super) registry: Arc<crate::shared_capture::CaptureFeeds>,
    pub(super) publisher: Arc<crate::shared_capture::Publisher>,
}

#[derive(Clone, Copy, Default)]
pub(super) enum EncoderInput<'a> {
    #[default]
    Standard,
    Shared(&'a Arc<crate::shared_capture::CaptureFeeds>),
    Hardware(VendorFrames),
}

pub(super) fn order_capture_sources<'a>(
    sources: &[&'a DesktopSource],
    encoder: Backend,
    main10: bool,
    chroma444: bool,
    secure_desktop: bool,
    native_wgc: &'a DesktopSource,
    native_duplication: &'a DesktopSource,
) -> Vec<&'a DesktopSource> {
    let mut ordered = Vec::new();
    for source in sources {
        if encoder == Backend::Nvenc
            || (matches!(encoder, Backend::AmdVce | Backend::QuickSync) && !chroma444)
        {
            match source {
                DesktopSource::GraphicsCapture { .. } => ordered.push(native_wgc),
                DesktopSource::Duplication { .. } => ordered.push(native_duplication),
                _ => {}
            }
        }
        if !(main10 || chroma444)
            || !matches!(source, DesktopSource::Gdi { .. })
            || (secure_desktop && matches!(source, DesktopSource::Gdi { .. }))
        {
            ordered.push(*source);
        }
    }
    ordered
}
