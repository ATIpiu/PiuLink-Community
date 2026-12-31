use crate::{
    commands::{Application, StreamSettings},
    native_session::{HttpResponse, PairedHost},
};
use rand::{rngs::OsRng, RngCore};
use roxmltree::{Document, Node};
use serde::Serialize;
use std::{
    borrow::Cow,
    net::{IpAddr, SocketAddr},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

use super::{
    cancelled,
    display::{check_response, Lease, Mode},
    wait, PromptBridge,
};

#[path = "../../../../../engines/rust/integration/portable/client_auto_bitrate.rs"]
mod bitrate_policy;

const APPLICATION_CHANGED: &str = "远端应用在重新连接前发生变化。请从应用列表重新选择。";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NegotiatedLaunch<'a> {
    #[serde(skip)]
    pub(super) application: Application,
    pub endpoint: &'a str,
    pub peer_address: String,
    pub rtsp_url: String,
    pub ri_key: [u8; 16],
    pub ri_key_id: i32,
    pub width: u32,
    pub height: u32,
    pub fps: u16,
    pub codec: &'a str,
    pub bitrate_kbps: u32,
    pub bitrate_ceiling_kbps: u32,
    pub audio_channels: u8,
    pub display_mode: &'a str,
    pub desktop_mouse_mode: bool,
    pub hdr: bool,
    pub enable_vsync: bool,
    pub auto_bitrate: bool,
    pub auto_bitrate_preference: &'a str,
    #[serde(flatten)]
    pub extras: Cow<'a, crate::profile_settings::StreamExtras>,
    pub app_version: Option<String>,
    pub gfe_version: Option<String>,
    pub server_codec_modes: Option<u32>,
    pub lease_id: &'a str,
    pub display_id: &'a str,
    pub remote_os: Option<String>,
    pub host_name: Option<String>,
    pub exclusive_display: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_map: Option<String>,
}

impl Drop for NegotiatedLaunch<'_> {
    fn drop(&mut self) {
        self.ri_key.zeroize();
        self.ri_key_id.zeroize();
        self.rtsp_url.zeroize();
    }
}

#[allow(dead_code)]
pub(super) fn negotiate<'a>(
    lease: &'a Lease<'_>,
    endpoint: &'a str,
    app: &str,
    settings: &'a StreamSettings,
    mode: Mode,
    label: &str,
    bridge: &PromptBridge<'_>,
    cancel: &AtomicBool,
    expected_app: Option<u32>,
    selected_app: Option<u32>,
) -> Result<NegotiatedLaunch<'a>, String> {
    negotiate_with_permit(
        lease,
        endpoint,
        app,
        settings,
        mode,
        label,
        bridge,
        cancel,
        expected_app,
        selected_app,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn negotiate_with_permit<'a>(
    lease: &'a Lease<'_>,
    endpoint: &'a str,
    app: &str,
    settings: &'a StreamSettings,
    mode: Mode,
    label: &str,
    bridge: &PromptBridge<'_>,
    cancel: &AtomicBool,
    expected_app: Option<u32>,
    selected_app: Option<u32>,
    renew_permit: Option<&dyn Fn() -> Result<Option<Zeroizing<String>>, String>>,
) -> Result<NegotiatedLaunch<'a>, String> {
    let host = lease.host;
    let application = published_application(host, app, selected_app.or(expected_app), cancel)?;
    let app_id = application.id.ok_or("Host 未返回所选应用的 ID。")?;
    if expected_app.is_some_and(|expected| expected != app_id) {
        return Err(APPLICATION_CHANGED.into());
    }
    let mut status = server_info(host, cancel)?;
    if status.current != 0 && status.current != app_id {
        if expected_app.is_some() {
            return Err(APPLICATION_CHANGED.into());
        }
        let answer = bridge.ask("streamReplace", label, "", "", None, None, cancel, None)?;
        if answer.decision != "approve" {
            return Err("已取消启动。远端应用仍保留。".into());
        }
        // The Host may go idle on its own while the confirmation is on screen.
        let before = status.current;
        status = server_info(host, cancel)?;
        if status.current != 0 && status.current != app_id {
            if status.current != before {
                return Err("远端应用在等待确认期间发生变化。请重新连接。".into());
            }
            end_other_app(host, cancel)?;
            status = server_info(host, cancel)?;
            if status.current != 0 && status.current != app_id {
                return Err("远端应用状态发生变化。请重新连接。".into());
            }
        }
    }
    cancelled(cancel)?;
    let mut key = Zeroizing::new([0u8; 16]);
    let mut key_id = Zeroizing::new([0u8; 4]);
    OsRng.fill_bytes(key.as_mut());
    OsRng.fill_bytes(key_id.as_mut());
    let key_id = Zeroizing::new(i32::from_be_bytes(*key_id));
    let (channels, mask) = audio(&settings.audio_configuration)?;
    let resume = status.current == app_id;
    let verb = if resume { "resume" } else { "launch" };
    let mut result = if resume { "resume" } else { "gamesession" };
    let (effective_hdr, effective_yuv444, clamped_for_h264) = effective_hdr_and_yuv444(
        &settings.video_codec,
        settings.enable_hdr,
        settings.extras.enable_yuv444,
    );
    if clamped_for_h264 {
        crate::settings::record_event_detail(
            "connect.host",
            format!(
                "codec {} does not support HDR/4:4:4; disabling incompatible flags (hdr: {} -> false, yuv444: {} -> false)",
                settings.video_codec, settings.enable_hdr, settings.extras.enable_yuv444
            ),
        );
        bridge.notify_toast("H.264 编码不支持 HDR 与 YUV 4:4:4，已自动关闭；如需开启请切换为 HEVC 或 AV1。");
    }
    let hdr = if effective_hdr {
        let display_data = query_dxgi_hdr_display_data();
        format!(
            "&hdrMode=1&clientHdrCapVersion=0&clientHdrCapSupportedFlagsInUint32=0&clientHdrCapMetaDataId=NV_STATIC_METADATA_TYPE_1&clientHdrCapDisplayData={display_data}"
        )
    } else {
        String::new()
    };
    let audio_mode = u8::from(settings.play_audio_on_host);
    let surround = (mask << 16) | u32::from(channels);
    let key_hex = Zeroizing::new(
        key.iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
    );
    let display_query = if !lease.id.is_empty() {
        format!("&piulinkPrepared={}", lease.id)
    } else if lease.exclusive {
        if !status.foundation_physical_modes || status.vdd_version == 0 {
            return Err("Sunshine 主机当前无法使用虚拟隐私屏。".into());
        }
        "&physicalScreenMode=off".into()
    } else {
        String::new()
    };
    let requested_gamepad = settings.extras.host_gamepad.as_str();
    let gamepad_query = if status.gamepad_modes.contains(&requested_gamepad) {
        format!("&gamepad={requested_gamepad}")
    } else {
        String::new()
    };
    let request = Zeroizing::new(format!(
        "{verb}?appid={app_id}&mode={}x{}x{}&additionalStates=1&sops=1&rikey={}&rikeyid={}{}&localAudioPlayMode={audio_mode}&continuousAudio=1&surroundAudioInfo={surround}&remoteControllersBitmap=1&gcmap=1&gcpersist=1{gamepad_query}{display_query}&corever=1",
        mode.width, mode.height, mode.fps, *key_hex, *key_id, hdr,
    ));
    let mut active_request = request;
    let mut response = host.game_request_cancellable(
        &active_request,
        Instant::now() + Duration::from_secs(20),
        Some(cancel),
    )?;
    let mut retried_gate = false;
    if !lease.id.is_empty() && is_launch_gate_not_ready(&response) {
        retried_gate = true;
        rearm_launch_gate_once(lease, renew_permit, cancel)?;
        response = host.game_request_cancellable(
            &active_request,
            Instant::now() + Duration::from_secs(20),
            Some(cancel),
        )?;
    }
    if resume && is_resume_rejected(&response) {
        if let Err(err) = end_other_app(host, cancel) {
            crate::settings::record_event_detail(
                "connect.host",
                format!("end_other_app before launch fallback failed: {err}"),
            );
        }
        active_request = Zeroizing::new(active_request.replacen("resume?", "launch?", 1));
        response = host.game_request_cancellable(
            &active_request,
            Instant::now() + Duration::from_secs(20),
            Some(cancel),
        )?;
        if !retried_gate && !lease.id.is_empty() && is_launch_gate_not_ready(&response) {
            rearm_launch_gate_once(lease, renew_permit, cancel)?;
            response = host.game_request_cancellable(
                &active_request,
                Instant::now() + Duration::from_secs(20),
                Some(cancel),
            )?;
        }
        result = "gamesession";
    }
    let xml = successful_xml(&response)?;
    let root = xml.root_element();
    if node(root, result) != Some("1") {
        let msg = format_host_rejection(response.status, Some(root), "Host 未确认启动所选应用");
        crate::settings::record_event_detail("connect.host", &msg);
        return Err(msg);
    }
    let peer = host.peer_addr();
    let rtsp_url = session_url(
        node(root, "sessionUrl0"),
        status.app_version.as_deref(),
        peer,
    )
    .ok_or("Host 没有返回有效的 RTSP 会话地址。")?;
    let remote_os = infer_remote_os(
        status.remote_os.as_deref(),
        lease.remote_os.as_deref(),
        &lease.display_id,
        status.gfe_version.as_deref(),
        status.app_version.as_deref(),
    );
    let host_name = (!label.trim().is_empty()).then(|| label.trim().to_owned());
    let key_map_spec = resolve_key_map_spec(settings, remote_os.as_deref(), host_name.as_deref());
    Ok(NegotiatedLaunch {
        application,
        endpoint,
        peer_address: match peer {
            std::net::SocketAddr::V6(addr) if addr.scope_id() != 0 => addr.to_string(),
            address => address.ip().to_canonical().to_string(),
        },
        rtsp_url,
        ri_key: *key,
        ri_key_id: *key_id,
        width: mode.width,
        height: mode.height,
        fps: mode.fps,
        codec: &settings.video_codec,
        bitrate_kbps: startup_bitrate(settings, mode, peer.ip()),
        bitrate_ceiling_kbps: bitrate_ceiling_kbps(settings),
        audio_channels: channels,
        display_mode: &settings.display_mode,
        desktop_mouse_mode: settings.desktop_mouse_mode,
        hdr: effective_hdr,
        enable_vsync: settings.enable_vsync,
        auto_bitrate: settings.auto_bitrate,
        auto_bitrate_preference: &settings.auto_bitrate_preference,
        extras: if settings.extras.enable_yuv444 && !effective_yuv444 {
            let mut clamped = settings.extras.clone();
            clamped.enable_yuv444 = false;
            Cow::Owned(clamped)
        } else {
            Cow::Borrowed(&settings.extras)
        },
        app_version: status.app_version.clone(),
        gfe_version: status.gfe_version.clone(),
        server_codec_modes: status.codec_modes,
        lease_id: &lease.id,
        display_id: &lease.display_id,
        remote_os,
        host_name,
        exclusive_display: lease.exclusive,
        key_map: Some(if key_map_spec.is_empty() {
            "none".to_owned()
        } else {
            key_map_spec
        }),
    })
}

fn is_macos_remote(remote_os: Option<&str>, host_name: Option<&str>) -> bool {
    if let Some(os) = remote_os.map(str::trim).filter(|s| !s.is_empty()) {
        return os.eq_ignore_ascii_case("macos")
            || os.eq_ignore_ascii_case("darwin")
            || os.eq_ignore_ascii_case("osx");
    }
    host_name.map(str::trim).is_some_and(|name| {
        let lower = name.to_ascii_lowercase();
        lower == "mac"
            || lower.contains("macos")
            || lower.contains("macbook")
            || lower.contains("imac")
            || lower.contains("mac mini")
            || lower.contains("mac-mini")
            || lower.contains("mac studio")
            || lower.contains("mac pro")
            || lower.contains("darwin")
    })
}

pub(crate) fn resolve_key_map_spec(
    settings: &StreamSettings,
    remote_os: Option<&str>,
    host_name: Option<&str>,
) -> String {
    let preset = crate::key_mapping::KeyMapPreset::parse(&settings.key_map_preset);
    let cross_macos = is_macos_remote(remote_os, host_name);
    let rules = crate::key_mapping::resolve_effective_rules(
        preset,
        cross_macos,
        &settings.key_mappings,
    );
    crate::key_mapping::format_spec(&rules)
}

fn infer_remote_os(
    server_os: Option<&str>,
    lease_os: Option<&str>,
    display_id: &str,
    gfe_version: Option<&str>,
    app_version: Option<&str>,
) -> Option<String> {
    if let Some(os) = server_os.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(os.to_ascii_lowercase());
    }
    if let Some(os) = lease_os.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(os.to_ascii_lowercase());
    }
    if display_id.starts_with("macos:")
        || gfe_version.is_some_and(|v| v.to_ascii_lowercase().contains("mac"))
        || app_version.is_some_and(|v| v.to_ascii_lowercase().contains("mac"))
    {
        return Some("macos".to_owned());
    }
    None
}

pub(super) fn release_retained_app(
    host: &PairedHost,
    expected_app: u32,
    label: &str,
    bridge: &PromptBridge<'_>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let confirm_app = || -> Result<bool, String> {
        match server_info(host, cancel)?.current {
            0 => Ok(false),
            id if id == expected_app => Ok(true),
            _ => Err(APPLICATION_CHANGED.into()),
        }
    };
    if !confirm_app()? {
        return Ok(());
    }
    let answer = bridge.ask("streamReconfigure", label, "", "", None, None, cancel, None)?;
    if answer.decision != "approve" {
        return Err("已保留原应用。选择之前的屏幕后可以恢复串流。".into());
    }
    if confirm_app()? {
        end_other_app(host, cancel)?;
    }
    Ok(())
}

fn bitrate_ceiling_kbps(settings: &StreamSettings) -> u32 {
    if settings.auto_bitrate {
        settings.bitrate_kbps.clamp(500, 500_000)
    } else {
        settings.bitrate_kbps
    }
}

fn startup_bitrate(settings: &StreamSettings, mode: Mode, peer: IpAddr) -> u32 {
    if !settings.auto_bitrate {
        return settings.bitrate_kbps;
    }
    let route = match peer.to_canonical() {
        IpAddr::V4(address) => match address.octets() {
            [100, 64..=127, ..] => 2,
            _ if address.is_private() => 1,
            _ => 0,
        },
        IpAddr::V6(address) if address.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0] => 2,
        IpAddr::V6(address) if address.is_unicast_link_local() => 1,
        _ => 0,
    };
    let preference = match settings.auto_bitrate_preference.as_str() {
        "stable" => 1,
        "quality" => 2,
        _ => 0,
    };
    match bitrate_policy::pl_client_auto_bitrate_startup(
        mode.width,
        mode.height,
        u32::from(mode.fps),
        route,
        preference,
        settings.bitrate_kbps,
    ) {
        0 => settings.bitrate_kbps,
        budget => budget,
    }
}

struct ServerInfo {
    current: u32,
    foundation_physical_modes: bool,
    gamepad_modes: Vec<&'static str>,
    vdd_version: u32,
    app_version: Option<String>,
    gfe_version: Option<String>,
    remote_os: Option<String>,
    codec_modes: Option<u32>,
}

fn server_info(host: &PairedHost, cancel: &AtomicBool) -> Result<ServerInfo, String> {
    server_info_until(host, Instant::now() + Duration::from_secs(15), cancel)
}

pub(crate) fn gamepad_modes(host: &PairedHost, cancel: &AtomicBool) -> Result<Vec<&'static str>, String> {
    Ok(server_info(host, cancel)?.gamepad_modes)
}

pub(super) fn foundation_display_support(host: &PairedHost, cancel: &AtomicBool) -> Result<Option<bool>, String> {
    let status = server_info(host, cancel)?;
    Ok(status.foundation_physical_modes.then_some(status.vdd_version > 0))
}

fn server_info_until(
    host: &PairedHost,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<ServerInfo, String> {
    let response = host.game_request_cancellable("serverinfo", deadline, Some(cancel))?;
    let xml = successful_xml(&response)?;
    let root = xml.root_element();
    if node(root, "PairStatus") != Some("1")
        || !node(root, "uniqueid").is_some_and(|id| id.eq_ignore_ascii_case(host.host_id()))
    {
        return Err("Host 没有确认当前配对身份。".into());
    }
    let state = node(root, "state").ok_or("主机未提供远端应用状态。")?;
    let reported = node(root, "currentgame")
        .and_then(|value| value.parse().ok())
        .ok_or("主机未提供有效的应用 ID。")?;
    let current = if state.ends_with("_SERVER_BUSY") {
        reported
    } else if state.ends_with("_SERVER_FREE") {
        0
    } else {
        return Err("主机返回了无法识别的远端应用状态。".into());
    };
    Ok(ServerInfo {
        current,
        gamepad_modes: ["auto", "x360", "ds4", "ds5"].into_iter().filter(|mode| {
            node(root, "PiuLinkGamepadModes").is_some_and(|list| list.split(',').any(|item| item.trim() == *mode))
        }).collect(),
        foundation_physical_modes: node(root, "FoundationPhysicalScreenModes") == Some("1"),
        vdd_version: node(root, "VddCapabilityVersion").and_then(|value| value.parse().ok()).unwrap_or(0),
        app_version: node(root, "appversion").map(str::to_owned),
        gfe_version: node(root, "GfeVersion").map(str::to_owned),
        remote_os: node(root, "PiuLinkHostOs")
            .or_else(|| node(root, "HostOs"))
            .or_else(|| node(root, "RemoteOs"))
            .or_else(|| node(root, "Platform"))
            .or_else(|| node(root, "os"))
            .map(str::to_owned),
        codec_modes: node(root, "ServerCodecModeSupport").and_then(|modes| modes.parse().ok()),
    })
}

fn published_application(
    host: &PairedHost,
    requested: &str,
    selected: Option<u32>,
    cancel: &AtomicBool,
) -> Result<Application, String> {
    let response = host.game_request_cancellable(
        "applist",
        Instant::now() + Duration::from_secs(15),
        Some(cancel),
    )?;
    let xml = successful_xml(&response)?;
    select_application(xml.root_element(), requested, selected)
}

fn select_application(
    root: Node<'_, '_>,
    requested: &str,
    selected: Option<u32>,
) -> Result<Application, String> {
    let published = crate::native_session::parse_app_list(root)?;
    let apps = published.into_iter().filter(|app| app.id.is_some());
    if let Some(id) = selected {
        let mut matches = apps.filter(|app| app.id == Some(id));
        let app = matches
            .next()
            .ok_or("Host 没有发布所选应用。请刷新应用列表。")?;
        if matches.next().is_some() {
            return Err("Host 为多个应用返回了同一个 ID。请在远端调整应用后重新连接。".into());
        }
        return Ok(app);
    }
    let mut exact = apps
        .clone()
        .filter(|app| app.name.eq_ignore_ascii_case(requested));
    if let Some(app) = exact.next() {
        if exact.next().is_some() {
            return Err("Host 上有多个同名应用。请在远端调整名称后重新连接。".into());
        }
        return Ok(app);
    }
    if requested.eq_ignore_ascii_case("Desktop") {
        let mut localized = apps.filter(|app| matches!(app.name.as_str(), "桌面" | "远程桌面"));
        if let Some(app) = localized.next() {
            if localized.next().is_some() {
                return Err("Host 发布了多个桌面入口。请从应用列表选择要打开的桌面。".into());
            }
            return Ok(app);
        }
    }
    Err("Host 没有发布所选应用。请刷新应用列表。".into())
}

fn end_other_app(host: &PairedHost, cancel: &AtomicBool) -> Result<(), String> {
    cancelled(cancel)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let response = host.game_request_cancellable("cancel", deadline, Some(cancel))?;
    let xml = read_xml(&response.body)?;
    let root = xml.root_element();
    let pending = response.status == 503 || root.attribute("status_code") == Some("503");
    let accepted = if pending {
        node(root, "cancel") == Some("0") && node(root, "cancelpending") == Some("1")
    } else {
        check_response(&response)?;
        root.attribute("status_code")
            .is_none_or(|code| code == "200")
            && node(root, "cancel") == Some("1")
    };
    if !accepted {
        let msg = format_host_rejection(response.status, Some(root), "Host 未接受结束当前应用的请求");
        crate::settings::record_event_detail("connect.host", &msg);
        return Err(msg);
    }
    loop {
        cancelled(cancel)?;
        if Instant::now() >= deadline {
            return Err("等待 Host 结束应用超时。".into());
        }
        if server_info_until(host, deadline, cancel)?.current == 0 {
            return Ok(());
        }
        wait(cancel, Duration::from_millis(60))?;
    }
}

fn is_h264_codec(codec: &str) -> bool {
    let normalized = codec.trim().to_ascii_lowercase();
    matches!(normalized.as_str(), "h.264" | "h264" | "avc")
}

fn format_hdr_display_data(
    red: [f32; 2],
    green: [f32; 2],
    blue: [f32; 2],
    white: [f32; 2],
    max_nits: f32,
    min_nits: f32,
    max_fall_nits: f32,
) -> String {
    let scale_xy = |v: f32| -> u16 { (v * 50_000.0).round().clamp(0.0, 65_535.0) as u16 };
    let max_lum = max_nits.round().clamp(0.0, 65_535.0) as u16;
    let min_lum = (min_nits * 10_000.0).round().clamp(0.0, 65_535.0) as u16;
    let max_fall = max_fall_nits.round().clamp(0.0, 65_535.0) as u16;
    format!(
        "{}x{}x{}x{}x{}x{}x{}x{}x{}x{}x{}",
        scale_xy(red[0]),
        scale_xy(red[1]),
        scale_xy(green[0]),
        scale_xy(green[1]),
        scale_xy(blue[0]),
        scale_xy(blue[1]),
        scale_xy(white[0]),
        scale_xy(white[1]),
        max_lum,
        min_lum,
        max_fall,
    )
}

#[cfg(windows)]
fn query_dxgi_hdr_display_data() -> String {
    use windows::core::Interface;
    use windows::Win32::Graphics::Dxgi::{
        Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, CreateDXGIFactory1, IDXGIFactory1,
        IDXGIOutput6,
    };

    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return "0x0x0x0x0x0x0x0x0x0x0".to_string();
    };
    let mut best_hdr: Option<String> = None;
    let mut best_primary: Option<String> = None;
    let mut adapter_idx = 0u32;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(adapter_idx) } {
        adapter_idx += 1;
        let mut out_idx = 0u32;
        while let Ok(output) = unsafe { adapter.EnumOutputs(out_idx) } {
            out_idx += 1;
            let Ok(output6) = output.cast::<IDXGIOutput6>() else {
                continue;
            };
            let Ok(desc) = (unsafe { output6.GetDesc1() }) else {
                continue;
            };
            if desc.MaxLuminance <= 0.0 {
                continue;
            }
            let formatted = format_hdr_display_data(
                desc.RedPrimary,
                desc.GreenPrimary,
                desc.BluePrimary,
                desc.WhitePoint,
                desc.MaxLuminance,
                desc.MinLuminance,
                desc.MaxFullFrameLuminance,
            );
            if desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
                return formatted;
            }
            if desc.DesktopCoordinates.left == 0 && desc.DesktopCoordinates.top == 0 {
                best_primary.get_or_insert(formatted);
            } else {
                best_hdr.get_or_insert(formatted);
            }
        }
    }
    best_primary
        .or(best_hdr)
        .unwrap_or_else(|| "0x0x0x0x0x0x0x0x0x0x0".to_string())
}

#[cfg(not(windows))]
fn query_dxgi_hdr_display_data() -> String {
    "0x0x0x0x0x0x0x0x0x0x0".to_string()
}

fn effective_hdr_and_yuv444(
    codec: &str,
    enable_hdr: bool,
    enable_yuv444: bool,
) -> (bool, bool, bool) {
    if is_h264_codec(codec) && (enable_hdr || enable_yuv444) {
        (false, false, true)
    } else {
        (enable_hdr, enable_yuv444, false)
    }
}

fn audio(config: &str) -> Result<(u8, u32), String> {
    match config {
        "stereo" => Ok((2, 0x3)),
        "5.1-surround" => Ok((6, 0x3f)),
        "7.1-surround" => Ok((8, 0x63f)),
        _ => Err("请选择有效的声音声道设置。".into()),
    }
}

fn valid_rtsp(url: &str) -> bool {
    let Some((scheme, authority)) = url.split_once("://") else {
        return false;
    };
    matches!(scheme, "rtsp" | "rtspenc" | "rtspru")
        && !authority.is_empty()
        && authority.len() <= 4096
        && !authority
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
}

fn session_url(
    advertised: Option<&str>,
    version: Option<&str>,
    mut peer: SocketAddr,
) -> Option<String> {
    if let Some(advertised) = advertised {
        return valid_rtsp(advertised).then(|| advertised.to_owned());
    }
    let mut version = version?.split('.');
    let major = version.next()?.parse::<u8>().ok()?;
    version.next()?.parse::<u16>().ok()?;
    let build = version.next()?.parse::<u16>().ok()?;
    let platform = version
        .next()
        .map_or(Some(0), |value| value.parse::<i32>().ok())?;
    if !(5..=7).contains(&major) || build >= 404 || platform < 0 {
        return None;
    }
    peer.set_port(48010);
    Some(format!("rtspru://{peer}"))
}

fn is_resume_rejected(response: &HttpResponse) -> bool {
    if response.status == 503 {
        return true;
    }
    let Ok(doc) = read_xml(&response.body) else {
        return false;
    };
    let root = doc.root_element();
    root.attribute("status_code") == Some("503") || node(root, "resume") == Some("0")
}

fn is_launch_gate_not_ready(response: &HttpResponse) -> bool {
    let Ok(doc) = read_xml(&response.body) else {
        return false;
    };
    let root = doc.root_element();
    let is_403 = response.status == 403 || root.attribute("status_code") == Some("403");
    if !is_403 {
        return false;
    }
    if let Some(code) = node(root, "error").map(str::trim) {
        if matches!(
            code,
            "launch_gate_not_ready" | "display_not_prepared" | "launch_permit_missing"
        ) {
            return true;
        }
    }
    root.attribute("status_message")
        .map(str::trim)
        .is_some_and(|msg| {
            msg.contains("Launch permit and display preparation gate are not ready")
                || msg.contains("Display preparation gate is not ready")
                || msg.contains("Launch permit is missing or expired")
        })
}

fn rearm_launch_gate_once(
    lease: &Lease<'_>,
    renew_permit: Option<&dyn Fn() -> Result<Option<Zeroizing<String>>, String>>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    crate::settings::record_event_detail(
        "connect.host",
        "launch gate not ready (403); waiting briefly and re-arming display gate once",
    );
    wait(cancel, Duration::from_millis(250))?;
    let renewed = match renew_permit {
        Some(renew) => renew()?,
        None => None,
    };
    lease.rearm(renewed.as_deref().map(String::as_str), cancel)
}

fn format_host_rejection(
    http_status: u16,
    root: Option<Node<'_, '_>>,
    prefix: &str,
) -> String {
    let xml_code = root
        .and_then(|r| r.attribute("status_code"))
        .map(str::trim)
        .filter(|c| !c.is_empty());
    let status_message = root
        .and_then(|r| r.attribute("status_message"))
        .map(str::trim)
        .filter(|m| !m.is_empty());
    let code_label = if let Some(code) = xml_code {
        format!(" ({code})")
    } else if !(200..300).contains(&http_status) {
        format!(" (HTTP {http_status})")
    } else {
        String::new()
    };
    match status_message {
        Some(msg) => format!("{prefix}{code_label}：{msg}"),
        None => format!("{prefix}{code_label}。"),
    }
}

fn successful_xml(response: &HttpResponse) -> Result<Document<'_>, String> {
    if !(200..300).contains(&response.status) {
        if let Ok(doc) = read_xml(&response.body) {
            let msg = format_host_rejection(
                response.status,
                Some(doc.root_element()),
                "Host 拒绝了应用控制请求",
            );
            crate::settings::record_event_detail("connect.host", &msg);
            return Err(msg);
        }
        return check_response(&response).map(|()| unreachable!());
    }
    let doc = read_xml(&response.body)?;
    if doc
        .root_element()
        .attribute("status_code")
        .is_some_and(|code| code != "200")
    {
        let msg = format_host_rejection(
            response.status,
            Some(doc.root_element()),
            "Host 拒绝了应用控制请求",
        );
        crate::settings::record_event_detail("connect.host", &msg);
        return Err(msg);
    }
    Ok(doc)
}

fn read_xml(input: &[u8]) -> Result<Document<'_>, String> {
    let text = std::str::from_utf8(input).map_err(|err| {
        crate::settings::record_event_detail("connect.host", format!("launch xml utf8 error: {err}"));
        "Host 返回了格式无效的应用数据。".to_owned()
    })?;
    let doc = Document::parse(text).map_err(|err| {
        crate::settings::record_event_detail("connect.host", format!("launch xml parse error: {err}"));
        "Host 返回了格式无效的应用数据。".to_owned()
    })?;
    if doc.root_element().has_tag_name("root") {
        Ok(doc)
    } else {
        crate::settings::record_event_detail("connect.host", "launch xml missing <root> element");
        Err("Host 返回了格式无效的应用数据。".into())
    }
}

fn node<'a>(root: Node<'a, '_>, tag: &str) -> Option<&'a str> {
    root.children()
        .find(|item| item.has_tag_name(tag))
        .and_then(|item| item.text())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_legacy_game_stream_synthesizes_a_missing_rtsp_address() {
        let peer = "[fe80::1%4]:47984".parse().unwrap();
        assert_eq!(
            session_url(None, Some("7.1.403.0"), peer).as_deref(),
            Some("rtspru://[fe80::1%4]:48010")
        );
        for version in [
            Some("7.1.404.0"),
            Some("7.1.403.-1"),
            Some("7.unknown"),
            None,
        ] {
            assert!(session_url(None, version, peer).is_none());
        }
        assert!(session_url(Some("HTTPS://127.0.0.1"), Some("7.1.403.0"), peer).is_none());
        assert_eq!(
            session_url(Some("rtspru://127.0.0.1:48010"), Some("7.1.403.0"), peer).as_deref(),
            Some("rtspru://127.0.0.1:48010")
        );
    }

    #[test]
    fn verified_peer_route_selects_the_shared_startup_budget_and_preserves_manual_mode() {
        let mut settings = StreamSettings {
            bitrate_kbps: 30_000,
            auto_bitrate: true,
            auto_bitrate_preference: "quality".into(),
            ..StreamSettings::default()
        };
        let mode = Mode {
            width: 1920,
            height: 1080,
            fps: 60,
        };
        assert_eq!(
            startup_bitrate(&settings, mode, "192.168.0.2".parse().unwrap()),
            28_000
        );
        assert_eq!(
            startup_bitrate(&settings, mode, "::ffff:100.64.0.2".parse().unwrap()),
            30_000
        );
        assert_eq!(
            startup_bitrate(&settings, mode, "2001:db8::2".parse().unwrap()),
            28_000
        );
        settings.bitrate_kbps = 6_000;
        assert_eq!(
            startup_bitrate(&settings, mode, "fd7a:115c:a1e0::3".parse().unwrap()),
            6_000
        );
        settings.auto_bitrate = false;
        settings.bitrate_kbps = 26_000;
        assert_eq!(
            startup_bitrate(&settings, mode, "192.168.0.2".parse().unwrap()),
            26_000
        );
    }

    #[test]
    fn default_desktop_accepts_one_known_alias_and_never_launches_an_unrelated_app() {
        let xml = |apps: &str| format!("<root>{apps}</root>");
        let root = xml("<App><AppTitle>游戏</AppTitle><ID>1</ID></App><App><AppTitle>桌面</AppTitle><ID>2</ID></App>");
        let document = Document::parse(&root).unwrap();
        assert_eq!(
            select_application(document.root_element(), "Desktop", None)
                .unwrap()
                .id,
            Some(2)
        );
        assert!(select_application(document.root_element(), "Not Desktop", None).is_err());
        let root = xml("<App><AppTitle>游戏</AppTitle><ID>1</ID></App>");
        let document = Document::parse(&root).unwrap();
        assert!(select_application(document.root_element(), "Desktop", None).is_err());
    }

    #[test]
    fn explicit_catalog_id_keeps_same_named_and_renamed_applications_distinct() {
        let root = Document::parse(concat!(
            "<root><App><AppTitle>Game</AppTitle><ID>10</ID></App>",
            "<App><AppTitle>Game</AppTitle><ID>20</ID></App></root>"
        ))
        .unwrap();
        assert!(select_application(root.root_element(), "Game", None).is_err());
        assert_eq!(
            select_application(root.root_element(), "Previous name", Some(20))
                .unwrap()
                .id,
            Some(20)
        );
        assert!(select_application(root.root_element(), "Game", Some(30)).is_err());
    }

    #[test]
    fn successful_xml_preserves_host_status_message_on_error() {
        let resp_503 = HttpResponse {
            status: 503,
            body: br#"<root status_code="503" status_message="silent audio output unavailable"/>"#.to_vec(),
        };
        let err = successful_xml(&resp_503).unwrap_err();
        assert!(err.contains("503"), "err={err}");
        assert!(err.contains("silent audio output unavailable"), "err={err}");

        let resp_200_rejected = HttpResponse {
            status: 200,
            body: br#"<root status_code="403" status_message="client certificate revoked"/>"#.to_vec(),
        };
        let err = successful_xml(&resp_200_rejected).unwrap_err();
        assert!(err.contains("403"), "err={err}");
        assert!(err.contains("client certificate revoked"), "err={err}");
    }

    #[test]
    fn auto_bitrate_respects_user_ceiling_below_120_mbps() {
        let mut settings = StreamSettings {
            bitrate_kbps: 20_000,
            auto_bitrate: true,
            ..StreamSettings::default()
        };
        assert_eq!(bitrate_ceiling_kbps(&settings), 20_000);
        settings.bitrate_kbps = 200_000;
        assert_eq!(bitrate_ceiling_kbps(&settings), 200_000);
        settings.bitrate_kbps = 100;
        assert_eq!(bitrate_ceiling_kbps(&settings), 500);
        settings.bitrate_kbps = 800_000;
        assert_eq!(bitrate_ceiling_kbps(&settings), 500_000);
    }

    #[test]
    fn h264_guards_hdr_and_yuv444_without_affecting_hevc_or_av1() {
        assert_eq!(
            effective_hdr_and_yuv444("H.264", true, true),
            (false, false, true)
        );
        assert_eq!(
            effective_hdr_and_yuv444("h264", true, false),
            (false, false, true)
        );
        assert_eq!(
            effective_hdr_and_yuv444("AVC", false, true),
            (false, false, true)
        );
        assert_eq!(
            effective_hdr_and_yuv444("H.264", false, false),
            (false, false, false)
        );
        assert_eq!(
            effective_hdr_and_yuv444("HEVC", true, true),
            (true, true, false)
        );
        assert_eq!(
            effective_hdr_and_yuv444("AV1", true, true),
            (true, true, false)
        );
        assert_eq!(
            effective_hdr_and_yuv444("auto", true, true),
            (true, true, false)
        );
    }

    #[test]
    fn formats_dxgi_hdr_display_data_correctly() {
        let s = format_hdr_display_data(
            [0.68, 0.32],
            [0.265, 0.69],
            [0.15, 0.06],
            [0.3127, 0.3290],
            1000.0,
            0.0005,
            600.0,
        );
        assert_eq!(s, "34000x16000x13250x34500x7500x3000x15635x16450x1000x5x600");
    }

    #[test]
    fn resolve_key_map_spec_handles_auto_cross_os_swap_and_custom_rules() {
        use crate::key_mapping::{KeyMappingRule, VK_CAPITAL, VK_LCONTROL, VK_LWIN};

        let mut settings = StreamSettings::default();
        assert_eq!(resolve_key_map_spec(&settings, Some("macos"), None), "");

        settings.key_map_preset = "auto_cross_os".into();
        let mac_spec = resolve_key_map_spec(&settings, Some("macos"), None);
        assert!(mac_spec.contains("162=91") && mac_spec.contains("91=162"));
        assert_eq!(resolve_key_map_spec(&settings, Some("windows"), None), "");
        let mac_name_spec = resolve_key_map_spec(&settings, None, Some("Office Mac Mini"));
        assert!(mac_name_spec.contains("162=91"));

        settings.key_map_preset = "swap_ctrl_meta".into();
        settings.key_mappings.push(KeyMappingRule {
            from: VK_CAPITAL,
            to: VK_LCONTROL,
        });
        let combined = resolve_key_map_spec(&settings, Some("windows"), None);
        assert!(combined.contains("20=162"));
        assert!(combined.contains(&format!("{VK_LCONTROL}={VK_LWIN}")));
    }
}
