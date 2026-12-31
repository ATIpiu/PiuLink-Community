use crate::{
    encoder_policy::{self, Backend, Probe, Selection},
    engine_config::{EncoderOptions, VideoSettings},
};
use std::os::windows::process::CommandExt;
use std::{
    process::{Command, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{s, w},
    Win32::{
        Foundation::FreeLibrary,
        Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ERROR_NOT_FOUND},
        System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
    },
};

pub use encoder_policy::Codec;
pub(crate) mod vendor_frames;
use vendor_frames::VendorFrames;

impl Codec {
    pub fn format(self) -> &'static str {
        match self {
            Self::Avc => "h264",
            Self::Hevc => "hevc",
            Self::Av1 => "av1",
        }
    }
    pub const ALL: [Self; 3] = [Self::Avc, Self::Hevc, Self::Av1];

    pub fn index(self) -> usize {
        match self {
            Self::Avc => 0,
            Self::Hevc => 1,
            Self::Av1 => 2,
        }
    }
    #[cfg(test)]
    pub fn random_access(self, frame: &[u8]) -> bool {
        frame.windows(4).any(|p| {
            p[..3] == [0, 0, 1]
                && crate::annexb::header_kind(p[3], self == Self::Hevc)
                    == crate::annexb::Kind::Reference
        })
    }
}

pub fn pixel_format(main10: bool, chroma444: bool) -> &'static str {
    match (main10, chroma444) {
        (false, false) => "nv12",
        (true, false) => "p010le",
        (false, true) => "yuv444p",
        (true, true) => "yuv444p10le",
    }
}

pub(crate) fn ffmpeg_for_backend(primary: &std::path::Path, backend: Backend) -> std::path::PathBuf {
    if VendorFrames::for_backend(backend).is_some() {
        let vendor = primary.with_file_name("vendor").join("ffmpeg-vendor.exe");
        if vendor.is_file() {
            return vendor;
        }
    }
    primary.to_owned()
}

#[test]
fn vendor_encoders_use_the_staged_worker_and_old_installations_use_primary() {
    let root = tempfile::tempdir().unwrap();
    let primary = root.path().join("ffmpeg.exe");
    let vendor = root.path().join("vendor").join("ffmpeg-vendor.exe");
    assert_eq!(ffmpeg_for_backend(&primary, Backend::QuickSync), primary);
    std::fs::create_dir(vendor.parent().unwrap()).unwrap();
    std::fs::write(&vendor, []).unwrap();
    for backend in Backend::ORDER {
        let expected = match backend {
            Backend::AmdVce | Backend::QuickSync => &vendor,
            _ => &primary,
        };
        assert_eq!(&ffmpeg_for_backend(&primary, backend), expected);
    }
}

#[test]
#[ignore = "requires a staged vendor worker, bundled primary FFmpeg and no AMD or Intel GPU"]
fn staged_vendor_probes_fall_back_to_software_without_vendor_hardware() {
    let primary = crate::media::encoder_path().unwrap();
    assert_ne!(ffmpeg_for_backend(&primary, Backend::QuickSync), primary);
    assert_eq!(adapter_present(0x1002), AdapterPresence::ConfirmedAbsent);
    assert_eq!(adapter_present(0x8086), AdapterPresence::ConfirmedAbsent);
    for preferred in [Backend::AmdVce, Backend::QuickSync] {
        let settings = VideoSettings::read(&format!("encoder={}", preferred.name()));
        let selection = select_for_displays(true, &settings, |backend| match backend {
            Backend::AmdVce | Backend::QuickSync => {
                let result = caps(backend, settings.encoder_options).profile;
                assert!(!result.avc);
                result
            }
            Backend::Software => caps(backend, settings.encoder_options).profile,
            // Restrict this fixture to the two missing vendors and the software fallback.
            _ => Probe::default(),
        }).unwrap().unwrap();
        assert_eq!(selection.backend, Backend::Software);
        let automatic = select_for_displays(true, &settings, |backend| {
            caps(backend, settings.encoder_options).profile
        }).unwrap().unwrap();
        assert!(!matches!(automatic.backend, Backend::AmdVce | Backend::QuickSync));
        eprintln!("Requested {}, selected {}", preferred.name(), automatic.backend.name());
    }
}

impl Backend {
    pub fn encoder(self, codec: Codec) -> Option<&'static str> {
        let encoders = match self {
            Self::Nvenc => ["h264_nvenc", "hevc_nvenc", "av1_nvenc"],
            Self::QuickSync => ["h264_qsv", "hevc_qsv", "av1_qsv"],
            Self::AmdVce => ["h264_amf", "hevc_amf", "av1_amf"],
            Self::MediaFoundation => ["h264_mf", "hevc_mf", "av1_mf"],
            // The optional software AV1 path is configured separately.
            Self::Software => ["libx264", "libx265", ""],
        };
        let name = encoders[codec.index()];
        (!name.is_empty()).then_some(name)
    }

    pub fn configure(
        self,
        command: &mut Command,
        codec: Codec,
        width: u32,
        height: u32,
        kbps: u32,
        fps: u32,
        refs: u32,
        options: EncoderOptions,
    ) -> bool {
        if self == Self::Software && codec == Codec::Av1 {
            let Some(preset) = options.software_av1_preset else {
                return false;
            };
            command.args([
                "-c:v", "libsvtav1",
                "-preset", preset,
                "-bufsize", &format!("{}k", (kbps / fps).max(1)),
                "-svtav1-params", "pred-struct=1:lookahead=0:rtc=1",
            ]);
            return true;
        }
        let Some(name) = self.encoder(codec) else {
            return false;
        };
        command.args(["-c:v", name]);
        match self {
            Self::Nvenc => {
                command.args([
                    "-preset",
                    &format!("p{}", options.nvenc.preset.unwrap_or(2)),
                    "-tune",
                    "ull",
                    "-bf",
                    "0",
                    "-delay",
                    "0",
                    "-zerolatency",
                    "1",
                    "-spatial-aq",
                    "1",
                    "-aq-strength",
                    "8",
                    "-rc",
                    "cbr",
                    "-bufsize",
                    &format!("{}k", (kbps / 20).max(kbps / fps).max(1)),
                    "-refs",
                    "1",
                ]);
                if refs != 0 {
                    command.args(["-dpb_size", &refs.to_string()]);
                }
                if let Some(pass) = options.nvenc.multipass {
                    let value = match pass {
                        "disabled" => "disabled",
                        "full_res" => "fullres",
                        _ => "qres",
                    };
                    command.args(["-multipass", value]);
                }
                if let Some(split) = options.nvenc.split {
                    eprintln!(
                        "WARN: codec: nvenc_split_encode={split} is not supported on the FFmpeg NVENC fallback path and will be ignored"
                    );
                }
                match codec {
                    Codec::Avc => {
                        command.args(["-aud", "1", "-bsf:v", "filter_units=remove_types=12"])
                    }
                    Codec::Hevc => {
                        command.args(["-aud", "1", "-bsf:v", "filter_units=remove_types=38"])
                    }
                    Codec::Av1 => command,
                };
            }
            Self::QuickSync => {
                command.args([
                    "-preset",
                    options.qsv_preset.unwrap_or("veryfast"),
                    "-low_power",
                    if options.qsv_low_power.unwrap_or(true) { "1" } else { "0" },
                    "-async_depth",
                    "1",
                    "-forced_idr",
                    "1",
                    "-low_delay_brc",
                    "1",
                    "-bf",
                    "0",
                ]);
                if codec == Codec::Avc {
                    if let Some(cavlc) = options.qsv_cavlc {
                        command.args(["-cavlc", if cavlc { "1" } else { "0" }]);
                    }
                }
            }
            Self::AmdVce => {
                let amf = options.amf;
                let usage = amf.usage.unwrap_or("ultralowlatency");
                let rate = amf.rate.unwrap_or("vbr_latency");
                let quality = amf.quality.unwrap_or("balanced");
                let enforce_hrd = if amf.enforce_hrd.unwrap_or(false) { "true" } else { "false" };
                let preencode = if amf.preanalysis.unwrap_or(false) { "true" } else { "false" };
                let vbaq = if amf.vbaq.unwrap_or(false) { "true" } else { "false" };
                let bufsize = format!("{}k", (kbps / fps.max(1)).max(1));
                command.args([
                    "-usage",
                    usage,
                    "-forced_idr",
                    "1",
                    "-rc",
                    rate,
                    "-quality",
                    quality,
                    "-preencode",
                    preencode,
                    "-enforce_hrd",
                    enforce_hrd,
                    "-filler_data",
                    "false",
                    "-async_depth",
                    "1",
                    "-bufsize",
                    &bufsize,
                ]);
                match codec {
                    Codec::Avc => {
                        let coder = amf.coder.unwrap_or("auto");
                        let profile = if coder == "cavlc" {
                            "constrained_baseline"
                        } else {
                            "high"
                        };
                        command.args([
                            "-latency",
                            "1",
                            "-frame_skipping",
                            "0",
                            "-bf",
                            "0",
                            "-coder",
                            coder,
                            "-profile:v",
                            profile,
                        ]);
                        if rate != "cqp" {
                            command.args(["-vbaq", vbaq]);
                        }
                        if let Some(max_au) = amf.max_au_size.filter(|&v| v >= 0) {
                            command.args(["-max_au_size", &max_au.to_string()]);
                        }
                    }
                    Codec::Hevc => {
                        let level = amf_hevc_level(width, height, fps);
                        command.args([
                            "-latency",
                            "1",
                            "-skip_frame",
                            "0",
                            "-gops_per_idr",
                            "1",
                            "-header_insertion_mode",
                            "idr",
                            "-level",
                            level,
                        ]);
                        if rate != "cqp" {
                            command.args(["-vbaq", vbaq]);
                        }
                        if let Some(max_au) = amf.max_au_size.filter(|&v| v >= 0) {
                            command.args(["-max_au_size", &max_au.to_string()]);
                        }
                    }
                    Codec::Av1 => {
                        command.args([
                            "-latency",
                            "lowest_latency",
                            "-skip_frame",
                            "0",
                            "-bf",
                            "0",
                        ]);
                    }
                }
            }
            Self::MediaFoundation => {
                command.args([
                    "-hw_encoding",
                    "1",
                    "-rate_control",
                    "cbr",
                    "-scenario",
                    "display_remoting",
                ]);
            }
            Self::Software => {
                command.args([
                    "-preset",
                    options.software_preset.unwrap_or("ultrafast"),
                    "-tune",
                    "zerolatency",
                    "-bufsize",
                    &format!("{kbps}k"),
                ]);
                if refs != 0 {
                    command.args(["-refs", &refs.to_string()]);
                }
                match codec {
                    Codec::Avc => {
                        command.args(["-x264-params", "aud=1:repeat-headers=1:scenecut=0"])
                    }
                    Codec::Hevc => command.args([
                        "-x265-params",
                        "info=0:aud=1:repeat-headers=1:scenecut=0:open-gop=0",
                    ]),
                    Codec::Av1 => unreachable!("software AV1 is not selected"),
                };
            }
        }
        true
    }
}

#[derive(Debug)]
pub struct NoActiveDisplay;

pub fn select(settings: &VideoSettings) -> Result<Option<Selection>, NoActiveDisplay> {
    select_for_displays(crate::display::encoder_probing_allowed(), settings, |backend| {
        caps(backend, settings.encoder_options).profile
    })
}

fn select_for_displays(
    allowed: bool,
    settings: &VideoSettings,
    probe: impl FnMut(Backend) -> Probe,
) -> Result<Option<Selection>, NoActiveDisplay> {
    // Check CCD before touching cached DXGI factories or launching probe processes.
    if !allowed {
        return Err(NoActiveDisplay);
    }
    Ok(encoder_policy::select(
        settings.encoder.as_deref(),
        settings.hevc,
        settings.av1,
        probe,
    ))
}

#[test]
fn inactive_displays_skip_probes_and_the_next_selection_can_recover() {
    let settings = VideoSettings::read("encoder=software");
    let mut probes = 0;
    for allowed in [false, true, false, true] {
        let before = probes;
        let selected = select_for_displays(allowed, &settings, |_| {
            probes += 1;
            Probe { avc: true, ..Probe::default() }
        });
        if allowed {
            assert_eq!(selected.unwrap().unwrap().backend, Backend::Software);
            assert_eq!(probes, before + 1);
        } else {
            assert!(matches!(selected, Err(NoActiveDisplay)));
            assert_eq!(probes, before);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct AdapterSignature {
    luid_low: u32,
    luid_high: i32,
    vendor_id: u32,
    device_id: u32,
    subsys_id: u32,
    revision: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AdapterPresence {
    Found,
    ConfirmedAbsent,
    EnumError,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProbeOutcome {
    Supported,
    Unsupported,
    TransientFailure,
}

impl ProbeOutcome {
    fn is_supported(self) -> bool {
        self == Self::Supported
    }

    fn is_transient(self) -> bool {
        self == Self::TransientFailure
    }
}

const PROBE_BACKEND_BUDGET: Duration = Duration::from_secs(12);
const PROBE_TRANSIENT_BACKOFF: Duration = Duration::from_secs(60);

fn hardware_adapters(factory: Option<&IDXGIFactory1>) -> (Vec<AdapterSignature>, bool) {
    const DXGI_ADAPTER_FLAG_SOFTWARE: u32 = 2;
    let Some(factory) = factory else {
        return (Vec::new(), true);
    };
    let mut result = Vec::new();
    let mut had_enum_error = false;
    for index in 0.. {
        let adapter = match unsafe { factory.EnumAdapters1(index) } {
            Ok(adapter) => adapter,
            Err(err) if err.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(_) => {
                had_enum_error = true;
                break;
            }
        };
        match unsafe { adapter.GetDesc1() } {
            Ok(desc) => {
                if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE != 0 {
                    continue;
                }
                result.push(AdapterSignature {
                    luid_low: desc.AdapterLuid.LowPart,
                    luid_high: desc.AdapterLuid.HighPart,
                    vendor_id: desc.VendorId,
                    device_id: desc.DeviceId,
                    subsys_id: desc.SubSysId,
                    revision: desc.Revision,
                });
            }
            Err(_) => {
                had_enum_error = true;
            }
        }
    }
    (result, had_enum_error)
}

fn adapter_presence_from_snapshot(
    vendor: u32,
    adapters: &[AdapterSignature],
    had_enum_error: bool,
) -> AdapterPresence {
    if adapters.iter().any(|a| a.vendor_id == vendor) {
        AdapterPresence::Found
    } else if had_enum_error {
        AdapterPresence::EnumError
    } else {
        AdapterPresence::ConfirmedAbsent
    }
}

struct ProbedBackend {
    factory: Option<IDXGIFactory1>,
    adapters: Vec<AdapterSignature>,
    checked: Instant,
    modes: EncoderModes,
    options: EncoderOptions,
}

fn cache_entry_reusable(
    cached_options: EncoderOptions,
    requested_options: EncoderOptions,
    avc_supported: bool,
    has_transient_failure: bool,
    age: Duration,
    factory_is_current: bool,
    cached_adapters: &[AdapterSignature],
    current_adapters: &[AdapterSignature],
) -> bool {
    if cached_options != requested_options {
        return false;
    }
    // If any optional codec/mode or DXGI pre-check suffered a transient failure (timeout,
    // budget exceeded, or enumeration error), allow bounded backoff retry even when AVC succeeded.
    if has_transient_failure && age >= PROBE_TRANSIENT_BACKOFF {
        return false;
    }
    if factory_is_current {
        // Negative probe results only need periodic rechecks while the DXGI factory is unchanged;
        // an 8s TTL caused /serverinfo health probes to block on ffmpeg/vendor re-probes (~800ms+).
        return avc_supported || age < PROBE_TRANSIENT_BACKOFF;
    }
    // Display topology shifts (e.g. activating a virtual display) invalidate IDXGIFactory1
    // without changing the physical GPU adapters that run the hardware encoder.
    avc_supported && !current_adapters.is_empty() && cached_adapters == current_adapters
}

#[derive(Clone, Copy, Default)]
struct EncoderModes {
    profile: Probe,
    hardware_420: [[bool; 2]; 3],
    has_transient_failure: bool,
}

impl EncoderModes {
    fn tested_input(self, vendor: VendorFrames, codec: Codec, main10: bool) -> Option<VendorFrames> {
        self.hardware_420[codec.index()][usize::from(main10)].then_some(vendor)
    }
}

pub(crate) fn hardware_frames(
    backend: Backend,
    codec: Codec,
    main10: bool,
    chroma444: bool,
    options: EncoderOptions,
) -> Option<VendorFrames> {
    if chroma444 {
        return None;
    }
    let vendor = VendorFrames::for_backend(backend)?;
    caps(backend, options).tested_input(vendor, codec, main10)
}

#[test]
fn hardware_input_requires_a_real_probe_for_the_requested_codec_and_depth() {
    let mut modes = EncoderModes::default();
    modes.profile.avc = true;
    assert_eq!(modes.tested_input(VendorFrames::Amf, Codec::Avc, false), None);
    modes.hardware_420[Codec::Hevc.index()][1] = true;
    assert_eq!(modes.tested_input(VendorFrames::Qsv, Codec::Hevc, true), Some(VendorFrames::Qsv));
    assert_eq!(modes.tested_input(VendorFrames::Qsv, Codec::Hevc, false), None);
    assert_eq!(modes.tested_input(VendorFrames::Qsv, Codec::Av1, true), None);
}

fn caps(backend: Backend, options: EncoderOptions) -> EncoderModes {
    static CACHE: [Mutex<Option<ProbedBackend>>; 5] = [const { Mutex::new(None) }; 5];
    let index = Backend::ORDER
        .iter()
        .position(|&item| item == backend)
        .unwrap();
    let mut cache = CACHE[index].lock().unwrap();
    let mut precreated_factory: Option<(Option<IDXGIFactory1>, Vec<AdapterSignature>, bool)> = None;
    if let Some(probed) = cache.as_mut() {
        let factory_is_current = probed.factory.as_ref().map_or_else(
            || probed.checked.elapsed() < PROBE_TRANSIENT_BACKOFF,
            |factory| unsafe { factory.IsCurrent().as_bool() },
        );
        if factory_is_current {
            if cache_entry_reusable(
                probed.options,
                options,
                probed.modes.profile.avc,
                probed.modes.has_transient_failure,
                probed.checked.elapsed(),
                true,
                &probed.adapters,
                &probed.adapters,
            ) {
                return probed.modes;
            }
        } else {
            let new_factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }.ok();
            let (new_adapters, new_enum_err) = hardware_adapters(new_factory.as_ref());
            if cache_entry_reusable(
                probed.options,
                options,
                probed.modes.profile.avc,
                probed.modes.has_transient_failure,
                probed.checked.elapsed(),
                false,
                &probed.adapters,
                &new_adapters,
            ) {
                probed.factory = new_factory;
                probed.checked = Instant::now();
                return probed.modes;
            }
            precreated_factory = Some((new_factory, new_adapters, new_enum_err));
        }
    }
    let (factory, adapters, had_enum_error) = precreated_factory.unwrap_or_else(|| {
        let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }.ok();
        let (adapters, had_enum_error) = hardware_adapters(factory.as_ref());
        (factory, adapters, had_enum_error)
    });
    let mut modes = EncoderModes::default();
    let budget_deadline = Instant::now() + PROBE_BACKEND_BUDGET;
    let (profile, transient_failure) = probe_backend(
        backend,
        options,
        &adapters,
        had_enum_error,
        budget_deadline,
        &mut modes.hardware_420,
    );
    modes.profile = profile;
    modes.has_transient_failure = transient_failure;
    *cache = Some(ProbedBackend {
        factory,
        adapters,
        checked: Instant::now(),
        modes,
        options,
    });
    modes
}

pub(crate) fn amf_hevc_level(width: u32, height: u32, fps: u32) -> &'static str {
    let pixels = u64::from(width) * u64::from(height);
    if pixels <= 8_912_896 {
        let sample_rate = pixels.saturating_mul(u64::from(fps.max(1)));
        if sample_rate <= 534_773_760 {
            return "5.1";
        } else if sample_rate <= 1_069_547_520 {
            return "5.2";
        }
    }
    "auto"
}

pub(crate) fn configure_amf_worker(command: &mut Command, options: crate::engine_config::AmfOptions) {
    for (key, value) in [
        ("PIULINK_CAPTURE_AMF_USAGE", options.usage),
        ("PIULINK_CAPTURE_AMF_QUALITY", options.quality),
        ("PIULINK_CAPTURE_AMF_RATE", options.rate),
        ("PIULINK_CAPTURE_AMF_CODER", options.coder),
    ] {
        if let Some(value) = value {
            command.env(key, value);
        } else {
            command.env_remove(key);
        }
    }
    for (key, value) in [
        ("PIULINK_CAPTURE_AMF_PREANALYSIS", options.preanalysis),
        ("PIULINK_CAPTURE_AMF_VBAQ", options.vbaq),
        ("PIULINK_CAPTURE_AMF_ENFORCE_HRD", options.enforce_hrd),
    ] {
        if let Some(value) = value {
            command.env(key, if value { "1" } else { "0" });
        } else {
            command.env_remove(key);
        }
    }
    const MAX_AU: &str = "PIULINK_CAPTURE_AMF_MAX_AU_SIZE";
    if let Some(max_au) = options.max_au_size {
        command.env(MAX_AU, max_au.to_string());
    } else {
        command.env_remove(MAX_AU);
    }
}

pub(crate) fn configure_qsv_worker(command: &mut Command, options: crate::engine_config::EncoderOptions) {
    if let Some(preset) = options.qsv_preset {
        command.env("PIULINK_CAPTURE_QSV_PRESET", preset);
    } else {
        command.env_remove("PIULINK_CAPTURE_QSV_PRESET");
    }
    if let Some(low_power) = options.qsv_low_power {
        command.env("PIULINK_CAPTURE_QSV_LOW_POWER", if low_power { "1" } else { "0" });
    } else {
        command.env_remove("PIULINK_CAPTURE_QSV_LOW_POWER");
    }
    if let Some(cavlc) = options.qsv_cavlc {
        command.env("PIULINK_CAPTURE_QSV_CAVLC", if cavlc { "1" } else { "0" });
    } else {
        command.env_remove("PIULINK_CAPTURE_QSV_CAVLC");
    }
}

pub(crate) fn configure_nvenc_worker(command: &mut Command, options: crate::engine_config::NvencOptions) {
    const PRESET: &str = "PIULINK_CAPTURE_NVENC_PRESET";
    if let Some(preset) = options.preset {
        command.env(PRESET, preset.to_string());
    } else {
        command.env_remove(PRESET);
    }
    for (key, value) in [
        ("PIULINK_CAPTURE_NVENC_MULTIPASS", options.multipass),
        ("PIULINK_CAPTURE_NVENC_SPLIT", options.split),
    ] {
        if let Some(value) = value {
            command.env(key, value);
        } else {
            command.env_remove(key);
        }
    }
}

fn probe_backend(
    backend: Backend,
    options: EncoderOptions,
    adapters: &[AdapterSignature],
    had_enum_error: bool,
    budget_deadline: Instant,
    hardware_420: &mut [[bool; 2]; 3],
) -> (Probe, bool) {
    let mut transient_failure = false;
    // Skip spawning probe child processes ONLY when the corresponding GPU vendor is confirmed absent.
    // On DXGI enumeration error, allow probing to proceed and mark transient failure so results are
    // not permanently negative-cached.
    let vendor_id = match backend {
        Backend::Nvenc => Some(0x10de),
        Backend::AmdVce => Some(0x1002),
        Backend::QuickSync => Some(0x8086),
        _ => None,
    };
    if let Some(vid) = vendor_id {
        match adapter_presence_from_snapshot(vid, adapters, had_enum_error) {
            AdapterPresence::ConfirmedAbsent => return (Probe::default(), false),
            AdapterPresence::EnumError => {
                eprintln!(
                    "Encoder probe ({:?}): DXGI adapter enumeration error; proceeding without skipping vendor 0x{:04x}",
                    backend, vid
                );
                transient_failure = true;
            }
            AdapterPresence::Found => {}
        }
    }
    let vendor = VendorFrames::for_backend(backend).filter(|input| {
        adapter_presence_from_snapshot(input.vendor(), adapters, had_enum_error)
            != AdapterPresence::ConfirmedAbsent
    });
    let amf_version = if backend == Backend::AmdVce { amf_runtime_version() } else { None };
    let native = |args: &[&str]| -> ProbeOutcome {
        if !matches!(backend, Backend::Nvenc | Backend::AmdVce | Backend::QuickSync) {
            return ProbeOutcome::Unsupported;
        }
        let Ok(path) = crate::media::encoder_path() else {
            return ProbeOutcome::TransientFailure;
        };
        let mut command = Command::new(path.with_file_name("piulink-dxgi-sdr.exe"));
        match backend {
            Backend::Nvenc => configure_nvenc_worker(&mut command, options.nvenc),
            Backend::AmdVce => configure_amf_worker(&mut command, options.amf),
            Backend::QuickSync => configure_qsv_worker(&mut command, options),
            _ => {}
        }
        run_probe_with_deadline(command.args(args).stdout(Stdio::null()), budget_deadline)
    };
    let check_profile = |codec: Codec, main10: bool, chroma444: bool| -> (ProbeOutcome, bool) {
        // Both the CPU-frame fallback and the hardware upload can use a GPU
        // distinct from the one that owns the monitor.
        if !encoder_policy::windows_hardware_profile_allowed(backend, codec, main10, chroma444, amf_version) {
            return (ProbeOutcome::Unsupported, false);
        }
        if Instant::now() >= budget_deadline {
            return (ProbeOutcome::TransientFailure, false);
        }
        let id = &codec.index().to_string();
        let native_outcome = if backend == Backend::AmdVce {
            if chroma444 {
                ProbeOutcome::Unsupported
            } else if main10 {
                native(&["--probe-amf-main10", id])
            } else {
                native(&["--probe-amf-encoder", id])
            }
        } else if backend == Backend::QuickSync {
            if chroma444 {
                ProbeOutcome::Unsupported
            } else if main10 {
                native(&["--probe-qsv-main10", id])
            } else {
                native(&["--probe-qsv-encoder", id])
            }
        } else if chroma444 {
            native(&["--probe-444", id, if main10 { "10" } else { "8" }])
        } else if main10 {
            native(&["--probe-main10", id])
        } else {
            native(&["--probe-encoder", id])
        };
        let mut saw_transient = native_outcome.is_transient();
        // Native GPU encoders (QuickSync oneVPL, NVENC, AMF) use shared GPU textures
        // directly without spawning ffmpeg-vendor.exe (which takes ~4 s per codec and
        // blows the 12 s probe budget). Skip the redundant vendor FFmpeg probe once
        // the native hardware probe succeeds.
        if matches!(backend, Backend::QuickSync | Backend::Nvenc | Backend::AmdVce)
            && native_outcome.is_supported()
        {
            return (ProbeOutcome::Supported, false);
        }
        if let Some(input) = vendor.filter(|_| !chroma444) {
            let hw_outcome = probe_ffmpeg(
                backend,
                codec,
                main10,
                false,
                options,
                Some(input),
                budget_deadline,
            );
            if hw_outcome.is_supported() {
                return (ProbeOutcome::Supported, true);
            }
            saw_transient |= hw_outcome.is_transient();
        }
        if native_outcome.is_supported() {
            return (ProbeOutcome::Supported, false);
        }
        if !(backend == Backend::Nvenc && (chroma444 || main10)) {
            let ff_outcome = probe_ffmpeg(
                backend,
                codec,
                main10,
                chroma444,
                options,
                None,
                budget_deadline,
            );
            if ff_outcome.is_supported() {
                return (ProbeOutcome::Supported, false);
            }
            saw_transient |= ff_outcome.is_transient();
        }
        let outcome = if saw_transient {
            ProbeOutcome::TransientFailure
        } else {
            ProbeOutcome::Unsupported
        };
        (outcome, false)
    };
    let (profile, mode_transient) = probe_modes_with_budget(
        check_profile,
        || {
            if backend != Backend::Nvenc {
                return ProbeOutcome::Unsupported;
            }
            if Instant::now() >= budget_deadline {
                return ProbeOutcome::TransientFailure;
            }
            native(&["--probe-rfi"])
        },
        budget_deadline,
        hardware_420,
    );
    let budget_exceeded = mode_transient && Instant::now() >= budget_deadline;
    if budget_exceeded {
        eprintln!(
            "Encoder probe ({:?}): overall budget ({}s) exceeded; deferring remaining optional codec probes",
            backend,
            PROBE_BACKEND_BUDGET.as_secs()
        );
    }
    // If AVC already succeeded and we only hit the overall budget on slower optional
    // codecs (e.g. AV1 / YUV444 on Intel Iris Xe), do not mark the cache entry as
    // transiently failed — otherwise every 60s backoff would re-run a blocking 12s
    // probe on /serverinfo and make port 48989 appear unresponsive.
    let retryable_mode_transient = mode_transient && !(profile.avc && budget_exceeded);
    (profile, transient_failure || retryable_mode_transient)
}

fn probe_modes_with_budget(
    mut check_profile: impl FnMut(Codec, bool, bool) -> (ProbeOutcome, bool),
    check_rfi: impl FnOnce() -> ProbeOutcome,
    budget_deadline: Instant,
    hardware_420: &mut [[bool; 2]; 3],
) -> (Probe, bool) {
    let mut any_transient = false;
    let (avc_outcome, avc_hw) = check_profile(Codec::Avc, false, false);
    any_transient |= avc_outcome.is_transient();
    if !avc_outcome.is_supported() {
        return (Probe::default(), any_transient);
    }
    hardware_420[Codec::Avc.index()][0] = avc_hw;

    let mut probe_codec_family = |codec: Codec, any_transient: &mut bool| -> (i32, [bool; 2], bool, bool) {
        let mut hw = [false; 2];
        if Instant::now() >= budget_deadline {
            *any_transient = true;
            return (1, hw, false, false);
        }
        let (ok8, hw8) = check_profile(codec, false, false);
        *any_transient |= ok8.is_transient();
        hw[0] = hw8;
        if !ok8.is_supported() {
            return (1, hw, false, false);
        }
        if Instant::now() >= budget_deadline {
            *any_transient = true;
            return (2, hw, false, false);
        }
        let (ok10, hw10) = check_profile(codec, true, false);
        *any_transient |= ok10.is_transient();
        hw[1] = hw10;
        let mode = if ok10.is_supported() { 3 } else { 2 };
        if Instant::now() >= budget_deadline {
            *any_transient = true;
            return (mode, hw, false, false);
        }
        let (yuv444, _) = check_profile(codec, false, true);
        *any_transient |= yuv444.is_transient();
        let yuv444_10 = if mode == 3 && yuv444.is_supported() {
            if Instant::now() >= budget_deadline {
                *any_transient = true;
                false
            } else {
                let (o10, _) = check_profile(codec, true, true);
                *any_transient |= o10.is_transient();
                o10.is_supported()
            }
        } else {
            false
        };
        (mode, hw, yuv444.is_supported(), yuv444_10)
    };

    // Encoder sessions are a limited GPU resource. Each helper must exit before
    // the next profile opens a session, since negative results are cached.
    let invalidate = if Instant::now() >= budget_deadline {
        any_transient = true;
        false
    } else {
        let rfi = check_rfi();
        any_transient |= rfi.is_transient();
        rfi.is_supported()
    };
    let hevc_res = probe_codec_family(Codec::Hevc, &mut any_transient);
    let av1_res = probe_codec_family(Codec::Av1, &mut any_transient);
    let avc_444 = if Instant::now() >= budget_deadline {
        any_transient = true;
        false
    } else {
        let (o, _) = check_profile(Codec::Avc, false, true);
        any_transient |= o.is_transient();
        o.is_supported()
    };

    hardware_420[Codec::Hevc.index()] = hevc_res.1;
    hardware_420[Codec::Av1.index()] = av1_res.1;
    (
        Probe {
            avc: true,
            hevc: hevc_res.0,
            av1: av1_res.0,
            yuv444: [avc_444, hevc_res.2, av1_res.2],
            yuv444_10: [false, hevc_res.3, av1_res.3],
            invalidate,
        },
        any_transient,
    )
}

#[cfg(test)]
fn probe_modes(
    mut check_profile: impl FnMut(Codec, bool, bool) -> (bool, bool),
    check_rfi: impl FnOnce() -> bool,
    hardware_420: &mut [[bool; 2]; 3],
) -> Probe {
    probe_modes_with_budget(
        |c, m10, c444| {
            let (ok, hw) = check_profile(c, m10, c444);
            (
                if ok {
                    ProbeOutcome::Supported
                } else {
                    ProbeOutcome::Unsupported
                },
                hw,
            )
        },
        || {
            if check_rfi() {
                ProbeOutcome::Supported
            } else {
                ProbeOutcome::Unsupported
            }
        },
        Instant::now() + PROBE_BACKEND_BUDGET,
        hardware_420,
    )
    .0
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn single_session_driver_reports_every_supported_profile() {
        use std::sync::Mutex;
        let session = Mutex::new(());
        let mut hardware = [[false; 2]; 3];
        let probe = probe_modes(
            |_, _, chroma444| {
                let Ok(_session) = session.try_lock() else { return (false, false) };
                std::thread::sleep(Duration::from_millis(2));
                (true, !chroma444)
            },
            || {
                let Ok(_session) = session.try_lock() else { return false };
                std::thread::sleep(Duration::from_millis(2));
                true
            },
            &mut hardware,
        );
        assert!(probe.avc && probe.invalidate);
        assert_eq!((probe.hevc, probe.av1), (3, 3));
        assert_eq!(probe.yuv444, [true; 3]);
        assert_eq!(probe.yuv444_10, [false, true, true]);
        assert_eq!(hardware, [[true, false], [true, true], [true, true]]);
    }

    fn sample_adapter(luid_low: u32) -> AdapterSignature {
        AdapterSignature {
            luid_low,
            luid_high: 0,
            vendor_id: 0x10de,
            device_id: 0x2b85,
            subsys_id: 0x1,
            revision: 0xa1,
        }
    }

    #[test]
    fn stale_factory_with_identical_hardware_adapters_reuses_probe_cache() {
        let opts = EncoderOptions::default();
        let adapters = [sample_adapter(42)];
        assert!(cache_entry_reusable(
            opts,
            opts,
            true,
            false,
            Duration::from_secs(120),
            false,
            &adapters,
            &adapters,
        ));
    }

    #[test]
    fn transient_optional_codec_failure_reprobes_after_backoff_even_when_avc_succeeded() {
        let opts = EncoderOptions::default();
        let adapters = [sample_adapter(42)];
        // Within backoff, reuse AVC-only result to avoid probe storms.
        assert!(cache_entry_reusable(
            opts,
            opts,
            true,
            true,
            Duration::from_secs(30),
            true,
            &adapters,
            &adapters,
        ));
        // After backoff, force re-probe so transiently failed HEVC/AV1 can recover.
        assert!(!cache_entry_reusable(
            opts,
            opts,
            true,
            true,
            Duration::from_secs(60),
            true,
            &adapters,
            &adapters,
        ));
        assert!(!cache_entry_reusable(
            opts,
            opts,
            true,
            true,
            Duration::from_secs(120),
            false,
            &adapters,
            &adapters,
        ));
    }

    #[test]
    fn adapter_presence_distinguishes_found_absent_and_enum_error() {
        let adapters = [sample_adapter(1)];
        assert_eq!(
            adapter_presence_from_snapshot(0x10de, &adapters, false),
            AdapterPresence::Found
        );
        assert_eq!(
            adapter_presence_from_snapshot(0x1002, &adapters, false),
            AdapterPresence::ConfirmedAbsent
        );
        assert_eq!(
            adapter_presence_from_snapshot(0x1002, &adapters, true),
            AdapterPresence::EnumError
        );
        assert_eq!(
            adapter_presence_from_snapshot(0x10de, &[], true),
            AdapterPresence::EnumError
        );
    }

    #[test]
    fn expired_budget_stops_optional_probes_gracefully_and_marks_transient() {
        let mut hardware = [[false; 2]; 3];
        let mut calls = 0usize;
        let past_deadline = Instant::now() - Duration::from_millis(1);
        let (probe, transient) = probe_modes_with_budget(
            |codec, _, _| {
                calls += 1;
                if codec == Codec::Avc {
                    (ProbeOutcome::Supported, true)
                } else {
                    (ProbeOutcome::Supported, true)
                }
            },
            || ProbeOutcome::Supported,
            past_deadline,
            &mut hardware,
        );
        assert!(probe.avc);
        assert_eq!(probe.hevc, 1);
        assert_eq!(probe.av1, 1);
        assert!(transient);
        // Only AVC was probed before the budget stopped optional probes.
        assert_eq!(calls, 1);
    }

    #[test]
    fn stale_factory_with_changed_empty_options_or_failed_avc_forces_reprobe() {
        let opts = EncoderOptions::default();
        let mut other = EncoderOptions::default();
        other.nvenc.preset = Some(4);
        let adapters_a = [sample_adapter(1)];
        let adapters_b = [sample_adapter(2)];

        assert!(!cache_entry_reusable(opts, opts, true, false, Duration::ZERO, false, &adapters_a, &adapters_b));
        assert!(!cache_entry_reusable(opts, opts, true, false, Duration::ZERO, false, &adapters_a, &[]));
        assert!(!cache_entry_reusable(opts, other, true, false, Duration::ZERO, false, &adapters_a, &adapters_a));
        assert!(!cache_entry_reusable(opts, opts, false, false, Duration::ZERO, false, &adapters_a, &adapters_a));
        assert!(cache_entry_reusable(opts, opts, false, false, Duration::from_secs(2), true, &adapters_a, &adapters_a));
        assert!(cache_entry_reusable(opts, opts, false, false, Duration::from_secs(10), true, &adapters_a, &adapters_a));
        assert!(!cache_entry_reusable(opts, opts, false, false, Duration::from_secs(61), true, &adapters_a, &adapters_a));
    }

    #[test]
    fn software_encoder_honors_sw_preset_for_avc_and_hevc() {
        let configured = VideoSettings::read("encoder=software\nsw_preset=veryfast");
        assert_eq!(configured.encoder_options.software_preset, Some("veryfast"));
        for codec in [Codec::Avc, Codec::Hevc] {
            let mut command = Command::new("ffmpeg");
            assert!(Backend::Software.configure(
                &mut command,
                codec,
                1920,
                1080,
                10_000,
                60,
                0,
                configured.encoder_options,
            ));
            let args: Vec<String> = command
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            let pos = args.iter().position(|a| a == "-preset").expect("preset arg");
            assert_eq!(args[pos + 1], "veryfast");
        }

        let default_opts = VideoSettings::read("encoder=software").encoder_options;
        assert_eq!(default_opts.software_preset, None);
        let mut command = Command::new("ffmpeg");
        assert!(Backend::Software.configure(
            &mut command,
            Codec::Avc,
            1920,
            1080,
            10_000,
            60,
            0,
            default_opts,
        ));
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let pos = args.iter().position(|a| a == "-preset").expect("preset arg");
        assert_eq!(args[pos + 1], "ultrafast");
    }
}

#[allow(dead_code)]
fn adapter_present(vendor: u32) -> AdapterPresence {
    let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }.ok();
    let (adapters, had_enum_error) = hardware_adapters(factory.as_ref());
    adapter_presence_from_snapshot(vendor, &adapters, had_enum_error)
}

fn amf_runtime_version() -> Option<u64> {
    #[cfg(target_pointer_width = "64")]
    let runtime_name = w!("amfrt64.dll");
    #[cfg(target_pointer_width = "32")]
    let runtime_name = w!("amfrt32.dll");

    // Factory.h defines AMFQueryVersion_Fn as a C calling convention function
    // returning AMF_RESULT, with an amf_uint64 output pointer.
    unsafe {
        let library = LoadLibraryExW(runtime_name, None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let version = GetProcAddress(library, s!("AMFQueryVersion")).and_then(|symbol| {
            let query = std::mem::transmute::<_, unsafe extern "C" fn(*mut u64) -> i32>(symbol);
            let mut version = 0;
            (query(&mut version) == 0).then_some(version)
        });
        let _ = FreeLibrary(library);
        version
    }
}

fn probe_ffmpeg(
    backend: Backend,
    codec: Codec,
    main10: bool,
    chroma444: bool,
    options: EncoderOptions,
    vendor: Option<VendorFrames>,
    budget_deadline: Instant,
) -> ProbeOutcome {
    let first = probe_ffmpeg_once(
        backend,
        codec,
        main10,
        chroma444,
        options,
        vendor,
        budget_deadline,
    );
    if first.is_supported() {
        return ProbeOutcome::Supported;
    }
    // Workaround for https://github.com/GPUOpen-LibrariesAndSDKs/AMF/issues/410
    // (1:1 with Sunshine src/video.cpp fallback_options for h264_amf).
    if backend == Backend::AmdVce
        && codec == Codec::Avc
        && options.amf.usage.unwrap_or("ultralowlatency") == "ultralowlatency"
        && Instant::now() < budget_deadline
    {
        let mut fallback = options;
        fallback.amf.usage = Some("lowlatency");
        let second = probe_ffmpeg_once(
            backend,
            codec,
            main10,
            chroma444,
            fallback,
            vendor,
            budget_deadline,
        );
        if second.is_supported() {
            return ProbeOutcome::Supported;
        }
        if first.is_transient() || second.is_transient() {
            return ProbeOutcome::TransientFailure;
        }
        return ProbeOutcome::Unsupported;
    }
    first
}

fn probe_ffmpeg_once(
    backend: Backend,
    codec: Codec,
    main10: bool,
    chroma444: bool,
    options: EncoderOptions,
    vendor: Option<VendorFrames>,
    budget_deadline: Instant,
) -> ProbeOutcome {
    if Instant::now() >= budget_deadline {
        return ProbeOutcome::TransientFailure;
    }
    let Ok(path) = crate::media::encoder_path() else {
        return ProbeOutcome::TransientFailure;
    };
    if backend == Backend::MediaFoundation && (main10 || chroma444)
        || backend == Backend::AmdVce && chroma444
        || backend == Backend::Software && codec == Codec::Av1
            && (chroma444 || options.software_av1_preset.is_none())
    {
        return ProbeOutcome::Unsupported;
    }
    let Ok(output) = tempfile::tempfile() else {
        return ProbeOutcome::TransientFailure;
    };
    let Ok(writer) = output.try_clone() else {
        return ProbeOutcome::TransientFailure;
    };
    let format = match (backend, main10, chroma444) {
        (Backend::Software, false, false) => "yuv420p",
        (Backend::Software, true, false) => "yuv420p10le",
        _ => pixel_format(main10, chroma444),
    };
    let mut command = Command::new(ffmpeg_for_backend(&path, backend));
    if let Some(vendor) = vendor {
        vendor.device(&mut command);
    }
    command.args([
        "-nostdin",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        &format!("color=size=320x240:rate=30,format={format}"),
    ]);
    if let Some(vendor) = vendor {
        vendor.upload(&mut command);
    } else {
        // An implicit conversion could make a codec pass with lower bit depth or chroma.
        command.args(["-pix_fmt", &format!("+{format}")]);
    }
    command.args([
        "-frames:v",
        "1",
        "-g",
        "30",
        "-b:v",
        "3000k",
        "-maxrate",
        "3000k",
    ]);
    if !backend.configure(&mut command, codec, 320, 240, 3000, 30, 0, options) {
        return ProbeOutcome::Unsupported;
    }
    let mux = if codec == Codec::Av1 {
        "obu"
    } else {
        codec.format()
    };
    match run_probe_with_deadline(command.args(["-f", mux, "pipe:1"]).stdout(writer), budget_deadline) {
        ProbeOutcome::Supported => {
            if output.metadata().is_ok_and(|info| info.len() > 0) {
                ProbeOutcome::Supported
            } else {
                ProbeOutcome::Unsupported
            }
        }
        other => other,
    }
}

fn run_probe_with_deadline(command: &mut Command, overall_deadline: Instant) -> ProbeOutcome {
    let now = Instant::now();
    if now >= overall_deadline {
        return ProbeOutcome::TransientFailure;
    }
    let Ok(mut probe) = command
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return ProbeOutcome::TransientFailure;
    };
    let deadline = (now + Duration::from_secs(6)).min(overall_deadline);
    loop {
        match probe.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    ProbeOutcome::Supported
                } else {
                    ProbeOutcome::Unsupported
                };
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = probe.kill();
                let _ = probe.wait();
                return ProbeOutcome::TransientFailure;
            }
        }
    }
}

#[cfg(test)]
mod option_tests {
    use super::*;

    #[test]
    fn nvenc_preset_reaches_worker_and_ffmpeg_with_stable_fallback() {
        for (value, expected) in [("1", Some(1)), ("7", Some(7)), ("0", None), ("8", None), ("bad", None)] {
            let options = VideoSettings::read(&format!("nvenc_preset={value}")).encoder_options;
            assert_eq!(options.nvenc.preset, expected);
            let mut child = Command::new("worker");
            configure_nvenc_worker(&mut child, options.nvenc);
            let env = child.get_envs().find(|(key, _)| *key == "PIULINK_CAPTURE_NVENC_PRESET")
                .unwrap().1;
            assert_eq!(env.map(|s| s.to_string_lossy().into_owned()), expected.map(|p| p.to_string()));
            let mut ffmpeg = Command::new("ffmpeg");
            assert!(Backend::Nvenc.configure(&mut ffmpeg, Codec::Avc, 1920, 1080, 3000, 30, 0, options));
            let args: Vec<_> = ffmpeg.get_args().collect();
            let preset = format!("p{}", expected.unwrap_or(2));
            assert!(args.windows(2).any(|pair| pair[0] == "-preset" && pair[1] == preset.as_str()));
        }
    }

    #[test]
    fn software_av1_requires_explicit_backend_and_mode() {
        for (configuration, expected_preset) in [
            ("", None),
            ("av1_mode=3", None),
            ("encoder=software", None),
            ("encoder=software\nav1_mode=1", None),
            ("encoder=software\nav1_mode=2", Some("11")),
            ("encoder=software\nav1_mode=3\nsw_preset=veryfast", Some("10")),
            ("encoder=software\nav1_mode=2\nsw_preset=unknown", Some("11")),
        ] {
            let options = VideoSettings::read(configuration).encoder_options;
            let mut command = Command::new("ffmpeg");
            assert_eq!(
                Backend::Software.configure(&mut command, Codec::Av1, 1920, 1080, 3000, 30, 0, options),
                expected_preset.is_some(),
            );
            let args: Vec<_> = command.get_args().collect();
            if let Some(preset) = expected_preset {
                assert!(args.windows(2).any(|p| p == ["-c:v", "libsvtav1"]));
                assert!(args.windows(2).any(|p| p == ["-preset", preset]));
                assert!(args.windows(2).any(|p| p == ["-bufsize", "100k"]));
            } else {
                assert!(args.is_empty());
            }
        }
    }

    #[test]
    fn passes_vendor_options_only_to_the_configured_backend_and_codec() {
        let options = VideoSettings::read(
            "amd_quality=quality\namd_usage=webcam\namd_rc=vbr_latency\namd_coder=ac\nqsv_preset=faster\nqsv_coder=vlc",
        ).encoder_options;
        let args = |backend: Backend, codec| {
            let mut command = Command::new("ffmpeg");
            assert!(backend.configure(&mut command, codec, 1920, 1080, 3000, 30, 0, options));
            command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect::<Vec<_>>()
        };
        let has = |args: &[String], option, value| args.windows(2).any(|pair| pair == [option, value]);
        let amf = args(Backend::AmdVce, Codec::Avc);
        for (option, value) in [
            ("-usage", "webcam"),
            ("-quality", "quality"),
            ("-rc", "vbr_latency"),
            ("-coder", "cabac"),
            ("-profile:v", "high"),
            ("-latency", "1"),
            ("-vbaq", "false"),
            ("-preencode", "false"),
            ("-frame_skipping", "0"),
            ("-filler_data", "false"),
            ("-async_depth", "1"),
            ("-bufsize", "100k"),
        ] {
            assert!(has(&amf, option, value), "missing {option} {value} in {amf:?}");
        }
        assert!(!amf.iter().any(|arg| arg == "-skip_frame"));
        let amf_hevc = args(Backend::AmdVce, Codec::Hevc);
        assert!(!amf_hevc.iter().any(|arg| arg == "-coder"));
        assert!(has(&amf_hevc, "-skip_frame", "0"));
        assert!(has(&amf_hevc, "-gops_per_idr", "1"));
        assert!(has(&amf_hevc, "-header_insertion_mode", "idr"));
        assert!(has(&amf_hevc, "-level", "5.1"));
        assert!(has(&amf_hevc, "-vbaq", "false"));
        assert!(has(&amf_hevc, "-async_depth", "1"));
        let amf_av1 = args(Backend::AmdVce, Codec::Av1);
        assert!(has(&amf_av1, "-latency", "lowest_latency"));
        assert!(has(&amf_av1, "-skip_frame", "0"));
        assert!(has(&amf_av1, "-bf", "0"));

        let qsv = args(Backend::QuickSync, Codec::Avc);
        assert!(has(&qsv, "-preset", "faster") && has(&qsv, "-cavlc", "1") && has(&qsv, "-low_power", "1"));
        assert!(!qsv.iter().any(|arg| arg == "-quality"));
        let qsv_hevc = args(Backend::QuickSync, Codec::Hevc);
        assert!(!qsv_hevc.iter().any(|arg| arg == "-cavlc"));
        assert!(has(&qsv_hevc, "-low_power", "1"));

        let qsv_defaults = VideoSettings::read("").encoder_options;
        let mut qsv_def_cmd = Command::new("ffmpeg");
        assert!(Backend::QuickSync.configure(&mut qsv_def_cmd, Codec::Hevc, 1920, 1080, 3000, 60, 0, qsv_defaults));
        let qsv_def_args: Vec<_> = qsv_def_cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(has(&qsv_def_args, "-preset", "veryfast"));
        assert!(has(&qsv_def_args, "-low_power", "1"));
    }

    #[test]
    fn amf_defaults_and_cavlc_profile_match_sunshine() {
        let defaults = VideoSettings::read("").encoder_options;
        let mut h264 = Command::new("ffmpeg");
        assert!(Backend::AmdVce.configure(&mut h264, Codec::Avc, 3840, 2160, 60_000, 60, 0, defaults));
        let h264_args: Vec<_> = h264.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let has = |args: &[String], k, v| args.windows(2).any(|p| p == [k, v]);
        assert!(has(&h264_args, "-usage", "ultralowlatency"));
        assert!(has(&h264_args, "-rc", "vbr_latency"));
        assert!(has(&h264_args, "-quality", "balanced"));
        assert!(has(&h264_args, "-vbaq", "false"));
        assert!(has(&h264_args, "-profile:v", "high"));
        assert!(has(&h264_args, "-bufsize", "1000k"));

        let cavlc = VideoSettings::read("amd_coder=cavlc\namd_vbaq=0\namd_max_au_size=400000").encoder_options;
        let mut h264_cavlc = Command::new("ffmpeg");
        assert!(Backend::AmdVce.configure(&mut h264_cavlc, Codec::Avc, 1920, 1080, 20_000, 60, 0, cavlc));
        let cavlc_args: Vec<_> = h264_cavlc.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(has(&cavlc_args, "-profile:v", "constrained_baseline"));
        assert!(has(&cavlc_args, "-vbaq", "false"));
        assert!(has(&cavlc_args, "-max_au_size", "400000"));

        assert_eq!(amf_hevc_level(3840, 2160, 60), "5.1");
        assert_eq!(amf_hevc_level(3840, 2160, 120), "5.2");
        assert_eq!(amf_hevc_level(3840, 2160, 240), "auto");
    }
}
