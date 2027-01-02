pub(crate) mod access;
mod clipboard;
mod display;
pub(crate) mod launch;
mod live;
mod microphone;
mod pipe;
mod player;
#[cfg(test)]
mod tests;

use crate::{
    commands::{Answer, Application, Display, Prompt, Reply, StreamSettings},
    native_session::{stream_advertisement_cancellable_staged, PairedHost},
};
use serde::Deserialize;
use serde_json::json;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::Zeroizing;

use display::{Inventory, Lease, Mode, PrepareError};
use pipe::{EnginePipe, ReadStatus};
pub(crate) use player::edit_key_mappings;
use player::{Player, StartOutcome};

const CANCELLED: &str = "串流操作已取消。";

#[derive(Clone, Copy)]
pub(crate) struct InviteAccess<'a> {
    pub host_id: Uuid,
    pub host_key: Option<&'a str>,
    pub secret: Option<&'a str>,
    pub companion_port: Option<u16>,
    pub file_route: Option<crate::native_files::FileRoute>,
}

impl<'a> InviteAccess<'a> {
    pub fn from_route(route: &'a crate::invite::Route) -> Self {
        Self {
            host_id: route.host_id(),
            host_key: route.host_key(),
            secret: route.access_secret(),
            companion_port: route.forwarded_companion_port(),
            file_route: route.file_route(),
        }
    }
}

pub(crate) fn display_inventory(address: &str, forwarded_port: Option<u16>, cancel: &AtomicBool) -> Result<Inventory, String> {
    let host = PairedHost::discover_cancellable(address, Some(cancel))?;
    Inventory::read(
        &host,
        forwarded_port.unwrap_or(host.companion_port()),
        Instant::now() + Duration::from_secs(15),
        cancel,
    )
}

pub(crate) struct StreamRequest<'a> {
    pub address: &'a str,
    pub app: &'a str,
    pub app_id: Option<u32>,
    pub display: Option<&'a str>,
    pub settings: &'a StreamSettings,
    pub privacy: bool,
    pub label: Option<&'a str>,
    pub initial_password: Option<&'a str>,
    pub unlock_profile: Option<Uuid>,
    pub invite: Option<InviteAccess<'a>>,
    pub auto_reconnect: bool,
    pub report_route_failure: bool,
    pub reconnect_to: Option<&'a RecoveryPeer>,
    pub expected_host: Option<Uuid>,
    pub paired_route: Option<&'a PairedHost>,
    pub reconfigure: Option<&'a ReconfigureControl>,
    pub reconfigure_app_id: Option<u32>,
    pub on_progress: &'a dyn Fn(&'static str),
    pub on_frame: &'a dyn Fn(Application, Uuid),
}

enum PlaybackEnd {
    Closed,
    RouteUnavailable(String),
    Interrupted(RecoveryPeer),
    Reconfigure(RecoveryPeer),
    FallbackH264,
}

/// The controller can request a single handoff after the first frame of each attempt.
#[derive(Default)]
pub struct ReconfigureControl {
    state: AtomicU8,
    displays: Mutex<Option<Vec<Display>>>,
}

impl ReconfigureControl {
    const IDLE: u8 = 0;
    const READY: u8 = 1;
    const REQUESTED: u8 = 2;

    pub fn is_ready(&self) -> bool {
        self.state.load(Ordering::Acquire) == Self::READY
    }

    pub fn request_stop(&self) -> bool {
        self.state
            .compare_exchange(
                Self::READY,
                Self::REQUESTED,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    }

    pub fn take_displays(&self) -> Option<Vec<Display>> {
        if !self.is_ready() {
            return None;
        }
        self.displays.lock().ok()?.take()
    }

    pub(crate) fn publish_displays(&self, displays: Vec<Display>) {
        if let Ok(mut slot) = self.displays.lock() {
            *slot = Some(displays);
        }
    }

    pub(crate) fn is_requested(&self) -> bool {
        self.state.load(Ordering::Acquire) == Self::REQUESTED
    }

    pub(crate) fn set_ready(&self, ready: bool) {
        self.state.store(
            if ready { Self::READY } else { Self::IDLE },
            Ordering::Release,
        );
    }
}

#[derive(PartialEq, Eq)]
pub struct RecoveryPeer {
    host_id: String,
    fingerprint: [u8; 32],
    app_id: Option<u32>,
}

impl RecoveryPeer {
    #[cfg(test)]
    pub(crate) fn for_window_test() -> Self {
        Self {
            host_id: "fixture-host".into(),
            fingerprint: [0x12; 32],
            app_id: Some(7),
        }
    }

    pub(crate) fn from_host(host: &PairedHost) -> Self {
        Self {
            host_id: host.host_id().to_string(),
            fingerprint: host.pinned_host_fingerprint(),
            app_id: None,
        }
    }

    pub(crate) fn app_id(&self) -> Option<u32> {
        self.app_id
    }

    fn verify(&self, host: &PairedHost) -> Result<(), String> {
        if !host.host_id().eq_ignore_ascii_case(&self.host_id) {
            return Err("保存的线路指向其他主机，已停止自动重连。".into());
        }
        if host.pinned_host_fingerprint() != self.fingerprint {
            return Err("主机配对证书已更改，请手动重新连接。".into());
        }
        Ok(())
    }
}
type PromptSender<'a> = dyn Fn(Prompt, mpsc::Sender<Answer>) + Send + Sync + 'a;

struct PromptBridge<'a> {
    send: &'a PromptSender<'a>,
    sequence: AtomicU64,
}

impl PromptBridge<'_> {
    fn notify(&self, kind: &str, host: &str) {
        let id = self.sequence.fetch_add(1, Ordering::Relaxed);
        let (response, _inbox) = mpsc::channel();
        (self.send)(
            Prompt {
                clipboard_privacy_filter: None,
                id,
                kind: kind.into(),
                host: host.into(),
                fingerprint: String::new(),
                status: String::new(),
                sequence: None,
                text: None,
            },
            response,
        );
    }

    fn notify_toast(&self, message: &str) {
        let id = self.sequence.fetch_add(1, Ordering::Relaxed);
        let (response, _inbox) = mpsc::channel();
        (self.send)(
            Prompt {
                clipboard_privacy_filter: None,
                id,
                kind: "toast_notice".into(),
                host: String::new(),
                fingerprint: String::new(),
                status: message.into(),
                sequence: None,
                text: None,
            },
            response,
        );
    }

    fn notify_switch_codec(&self, host: &str, codec: &str) {
        let id = self.sequence.fetch_add(1, Ordering::Relaxed);
        let (response, _inbox) = mpsc::channel();
        (self.send)(
            Prompt {
                clipboard_privacy_filter: None,
                id,
                kind: "switch_video_codec".into(),
                host: host.into(),
                fingerprint: String::new(),
                status: codec.into(),
                sequence: None,
                text: None,
            },
            response,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn ask(
        &self,
        kind: &str,
        host: &str,
        fingerprint: &str,
        status: &str,
        clipboard_sequence: Option<u32>,
        clipboard_text: Option<&str>,
        cancel: &AtomicBool,
        deadline: Option<Instant>,
    ) -> Result<Answer, String> {
        cancelled(cancel)?;
        let id = self.sequence.fetch_add(1, Ordering::Relaxed);
        let (response, inbox) = mpsc::channel();
        (self.send)(
            Prompt {
                clipboard_privacy_filter: None,
                id,
                kind: kind.into(),
                host: host.into(),
                fingerprint: fingerprint.into(),
                status: status.into(),
                sequence: clipboard_sequence,
                text: clipboard_text.map(str::to_owned),
            },
            response,
        );
        loop {
            cancelled(cancel)?;
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Err("等待操作超时。".into());
            }
            match inbox.recv_timeout(Duration::from_millis(100)) {
                Ok(answer) if answer.id == id => return Ok(answer),
                Ok(_) => return Err("无法确认客户端窗口的响应。".into()),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("客户端窗口已关闭。".into())
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

pub(crate) fn run(
    request: StreamRequest<'_>,
    cancel: &AtomicBool,
    prompt: impl Fn(Prompt, mpsc::Sender<Answer>) + Send + Sync,
) -> Result<Reply, String> {
    let privacy = request.settings.extras.clipboard_privacy_filter;
    let forward = |mut msg: Prompt, tx| {
        if msg.kind == "clipboard" {
            msg.clipboard_privacy_filter = Some(privacy);
        }
        prompt(msg, tx)
    };
    let prompts = PromptBridge {
        send: &forward,
        sequence: AtomicU64::new(1),
    };
    let result = run_stream(request, cancel, &prompts);
    if cancel.load(Ordering::Acquire) {
        return Ok(Reply::Cancelled);
    }
    match result {
        Ok(PlaybackEnd::Closed | PlaybackEnd::FallbackH264) => Ok(Reply::StreamClosed),
        Ok(PlaybackEnd::RouteUnavailable(error)) => Ok(Reply::StreamRouteUnavailable(error)),
        Ok(PlaybackEnd::Interrupted(peer)) => Ok(Reply::StreamInterrupted(peer)),
        Ok(PlaybackEnd::Reconfigure(peer)) => Ok(Reply::StreamReadyToReconfigure(peer)),
        Err(error) if error == CANCELLED => Ok(Reply::Cancelled),
        Err(error) => Err(error),
    }
}

pub(crate) fn validate_stream_settings_for_run(
    raw: &StreamSettings,
) -> Result<StreamSettings, String> {
    let mut normalized = raw.clone();
    crate::devices::normalize_stream_settings(&mut normalized);
    let _ = Mode::parse(&normalized)?;
    normalized.extras.validate()?;
    if !matches!(
        normalized.video_codec.as_str(),
        "auto" | "H.264" | "HEVC" | "AV1"
    ) || !matches!(
        normalized.display_mode.as_str(),
        "fullscreen" | "windowed" | "borderless"
    ) || !matches!(
        normalized.audio_configuration.as_str(),
        "stereo" | "5.1-surround" | "7.1-surround"
    ) || !matches!(
        normalized.auto_bitrate_preference.as_str(),
        "balanced" | "stable" | "quality"
    ) {
        return Err("画面模式、编码或声道设置无效。".into());
    }
    Ok(normalized)
}

fn run_stream(
    request: StreamRequest<'_>,
    cancel: &AtomicBool,
    prompts: &PromptBridge<'_>,
) -> Result<PlaybackEnd, String> {
    cancelled(cancel)?;
    let app = request.app.trim();
    if app.is_empty()
        || app.starts_with('-')
        || app.contains(['\0', '\r', '\n'])
        || app.len() > 1024
    {
        return Err("请选择有效的远端应用。".into());
    }
    let normalized_settings = validate_stream_settings_for_run(request.settings)?;
    let request = StreamRequest {
        settings: &normalized_settings,
        ..request
    };
    let mode = Mode::parse(request.settings)?;
    let session_id = next_session_id();
    let started = Instant::now();
    let address = crate::devices::Endpoint::parse_persisted(request.address)?.moonlight_target();
    let player = Player::find()?;
    let label = request.label.unwrap_or(&address);
    let announcement = match request.paired_route {
        Some(peer) => peer.advertisement(),
        None => match stream_advertisement_cancellable_staged(&address, Some(cancel))
            .inspect_err(|(stage, err)| {
                log_session_failure(
                    cancel,
                    &session_id,
                    started,
                    "connect.host",
                    format!("stage={stage} host: {err}"),
                )
            })
            .map_err(|(_, err)| err)
        {
            Ok(announcement) => announcement,
            Err(error) if request.report_route_failure => {
                return Ok(PlaybackEnd::RouteUnavailable(error))
            }
            Err(error) => return Err(error),
        },
    };
    if request.expected_host.is_some_and(|expected| announcement.host_id.parse::<Uuid>().ok() != Some(expected)) {
        return Err(crate::devices::routes::WRONG_HOST.into());
    }
    let reconnected_host = if let Some(expected) = request
        .reconnect_to
        .filter(|_| request.paired_route.is_none())
    {
        if !announcement.host_id.eq_ignore_ascii_case(&expected.host_id) {
            return Err("保存的线路指向其他主机，已停止自动重连。".into());
        }
        let host = PairedHost::from_advertisement(&announcement)?;
        expected.verify(&host)?;
        Some(host)
    } else {
        None
    };
    let known_host = request.paired_route.or(reconnected_host.as_ref());
    if let (Some(expected), Some(peer)) = (request.reconnect_to, request.paired_route) {
        expected.verify(peer)?;
    }
    let port = request
        .invite
        .and_then(|invite| invite.companion_port)
        .unwrap_or(announcement.companion_port);
    let authorize_with = |initial_password: Option<&str>| {
        (request.on_progress)("正在验证主机授权…");
        access::authorize(
            &announcement,
            port,
            request.invite,
            label,
            initial_password,
            prompts,
            cancel,
            request.on_progress,
        )
        .inspect_err(|err| log_session_failure(cancel, &session_id, started, "connect.auth", format!("auth: {err}")))
    };
    let authorize = || authorize_with(None);
    let permit = authorize_with(request.initial_password)?;
    cancelled(cancel)?;
    let newly_paired;
    let host = match known_host {
        Some(host) => host,
        None => {
            newly_paired = PairedHost::from_advertisement(&announcement)
                .inspect_err(|err| log_session_failure(cancel, &session_id, started, "connect.pair", format!("pair: {err}")))?;
            &newly_paired
        }
    };
    if permit.is_none() && request.invite.is_none() && !announcement.device_access {
        if let Some(has_vdd) = launch::foundation_display_support(host, cancel)? {
            if request.display.is_some() || request.settings.extras.gather_windows || request.settings.extras.display_scale_percent != 0 {
                return Err("该主机使用 Sunshine 显示策略。请在本机选择自动显示器并关闭 PiuLink 的窗口集中和缩放。".into());
            }
            if request.privacy && !has_vdd {
                return Err("Sunshine 主机没有公布虚拟显示驱动支持，无法启动隐私屏。".into());
            }
            let lease = Lease::foundation(host, port, request.privacy);
            return playback(&player, &lease, &address, app, &request, mode, label, false, None, prompts, cancel, &session_id, started);
        }
    }
    if request.invite.is_none() && request.reconnect_to.is_none() {
        if let Some(profile) = request.unlock_profile {
            let target = profile.to_string();
            if !crate::devices::has_mac(&target) {
                if let Some(mac) = host.read_wake_mac(Some(cancel)) {
                    crate::devices::remember_mac(&target, &mac, cancel);
                }
            }
        }
    }
    // Only a route already authenticated with the profile's original certificate
    // can receive a saved login credential. Re-pairing can proceed without it.
    if let (Some(profile), Some(verified), Some(peer_id)) = (request.unlock_profile, request.paired_route, request.expected_host) {
        if let Ok(Some(credential)) = crate::devices::unlock_store::load(profile, peer_id, verified.pinned_host_fingerprint()) {
            verified.trigger_auto_unlock(&credential, port, Some(cancel));
        }
    }
    (request.on_progress)("正在准备主机显示器…");
    let inventory = Inventory::read(host, port, Instant::now() + Duration::from_secs(15), cancel)
        .inspect_err(|err| log_session_failure(cancel, &session_id, started, "connect.control", format!("inventory: {err}")))?;
    let mut mode = mode;
    let needs_host_primary = request
        .unlock_profile
        .is_some_and(|id| !crate::devices::profile_has_saved_settings(id));
    if needs_host_primary {
        if let Some(target) = inventory
            .displays
            .iter()
            .find(|d| d.is_primary)
            .or_else(|| inventory.displays.first())
        {
            if let (Some(w), Some(h)) = (target.width, target.height) {
                if (640..=7680).contains(&w) && (480..=4320).contains(&h) {
                    mode.width = w;
                    mode.height = h;
                    if let Some(rr) = target.refresh_rate {
                        let rounded = rr.round() as u32;
                        if (30..=240).contains(&rounded) {
                            mode.fps = rounded as u16;
                        }
                    }
                    if needs_host_primary {
                        if let Some(profile_id) = request.unlock_profile {
                            crate::devices::persist_live_stream_mode(
                                profile_id,
                                mode.width,
                                mode.height,
                                Some(mode.fps),
                                Some(&target.device_id),
                            );
                        }
                    }
                }
            }
        }
    }
    if !request.privacy {
        if let Some(requested_id) = request.display.filter(|value| !value.is_empty()) {
            let exists = inventory
                .displays
                .iter()
                .any(|d| d.device_id.eq_ignore_ascii_case(requested_id));
            if !exists {
                let fallback_name = inventory
                    .displays
                    .iter()
                    .find(|d| d.is_primary && !d.is_virtual)
                    .or_else(|| inventory.displays.iter().find(|d| !d.is_virtual))
                    .or_else(|| inventory.displays.first())
                    .map(|d| d.name.as_str())
                    .unwrap_or("默认显示器");
                eprintln!(
                    "Stream display fallback: requested display '{requested_id}' not found; switching to '{fallback_name}'"
                );
                (request.on_progress)("所选屏幕已断开，已自动切换至默认显示器…");
            }
        }
    }
    let prepare = |permit: Option<&str>| {
        Lease::prepare(
            host,
            port,
            &inventory,
            request.display,
            mode,
            request.settings,
            request.privacy,
            permit,
            cancel,
        )
    };
    let prepared = match (
        prepare(permit.as_deref().map(String::as_str)),
        request.reconfigure_app_id,
    ) {
        (Err(PrepareError::RetainedApplication), Some(expected_app)) => {
            launch::release_retained_app(host, expected_app, label, prompts, cancel)?;
            let renewed = authorize()?;
            prepare(renewed.as_deref().map(String::as_str))
        }
        (result, _) => result,
    };
    drop(permit);
    let lease = prepared
        .map_err(PrepareError::message)
        .inspect_err(|err| {
            log_session_failure(
                cancel,
                &session_id,
                started,
                "connect.control",
                format!("stage=lease_prepare lease_prepare: {err}"),
            )
        })?;
    if let Some(control) = request.reconfigure {
        control.publish_displays(inventory.to_command_displays());
    }
    let outcome = playback(
        &player,
        &lease,
        &address,
        app,
        &request,
        mode,
        label,
        inventory.live(),
        Some(&authorize),
        prompts,
        cancel,
        &session_id,
        started,
    );
    let released = lease.finish();
    if matches!(outcome, Ok(PlaybackEnd::FallbackH264)) {
        if let Err(err) = released {
            log_session_failure(
                cancel,
                &session_id,
                started,
                "connect.control",
                format!("lease_finish_before_h264: {err}"),
            );
            return Err("切换 H.264 重连前未能确认主机释放旧显示会话，请重试。".into());
        }
        let mut h264_settings = request.settings.clone();
        h264_settings.video_codec = "H.264".into();
        h264_settings.enable_hdr = false;
        h264_settings.extras.enable_yuv444 = false;
        let fallback_request = StreamRequest {
            address: request.address,
            app: request.app,
            app_id: request.app_id,
            display: request.display,
            settings: &h264_settings,
            privacy: request.privacy,
            label: request.label,
            initial_password: None,
            unlock_profile: request.unlock_profile,
            invite: request.invite,
            auto_reconnect: request.auto_reconnect,
            report_route_failure: request.report_route_failure,
            reconnect_to: request.reconnect_to,
            expected_host: request.expected_host,
            paired_route: request.paired_route,
            reconfigure: request.reconfigure,
            reconfigure_app_id: request.reconfigure_app_id,
            on_progress: request.on_progress,
            on_frame: request.on_frame,
        };
        let renewed_permit = authorize()?;
        let fallback_lease = Lease::prepare(
            host,
            port,
            &inventory,
            fallback_request.display,
            mode,
            fallback_request.settings,
            fallback_request.privacy,
            renewed_permit.as_deref().map(String::as_str),
            cancel,
        )
        .map_err(PrepareError::message)
        .inspect_err(|err| {
            log_session_failure(
                cancel,
                &session_id,
                started,
                "connect.control",
                format!("stage=lease_prepare_h264 lease_prepare: {err}"),
            )
        })?;
        drop(renewed_permit);
        let fallback_outcome = playback(
            &player,
            &fallback_lease,
            &address,
            app,
            &fallback_request,
            mode,
            label,
            inventory.live(),
            Some(&authorize),
            prompts,
            cancel,
            &session_id,
            started,
        );
        let fallback_released = fallback_lease.finish();
        return match (fallback_outcome, fallback_released) {
            (Ok(PlaybackEnd::Closed | PlaybackEnd::Reconfigure(_)), Err(err)) => {
                log_session_failure(cancel, &session_id, started, "connect.control", format!("lease_finish: {err}"));
                Err("串流已结束，未能确认主机恢复了显示器设置。".into())
            }
            (Ok(PlaybackEnd::FallbackH264), _) => Ok(PlaybackEnd::Closed),
            (outcome, _) => outcome,
        };
    }
    match (outcome, released) {
        (Ok(PlaybackEnd::Closed | PlaybackEnd::Reconfigure(_)), Err(err)) => {
            log_session_failure(cancel, &session_id, started, "connect.control", format!("lease_finish: {err}"));
            Err("串流已结束，未能确认主机恢复了显示器设置。".into())
        }
        (outcome, _) => outcome,
    }
}

#[allow(clippy::too_many_arguments)]
fn playback(
    player: &Player,
    lease: &Lease<'_>,
    endpoint: &str,
    app: &str,
    request: &StreamRequest<'_>,
    mode: Mode,
    label: &str,
    live: bool,
    renew_permit: Option<&dyn Fn() -> Result<Option<Zeroizing<String>>, String>>,
    prompts: &PromptBridge<'_>,
    cancel: &AtomicBool,
    session_id: &str,
    started: Instant,
) -> Result<PlaybackEnd, String> {
    let settings = request.settings;
    let reconfigure = request.reconfigure;
    (request.on_progress)("正在启动远端应用…");
    let mut pipe = EnginePipe::new()?;
    let parameters = launch::negotiate_with_permit(
        lease,
        endpoint,
        app,
        settings,
        mode,
        label,
        prompts,
        cancel,
        request.reconfigure_app_id,
        request.app_id,
        renew_permit,
    )
    .inspect_err(|err| log_session_failure(cancel, &session_id, started, "connect.rtsp", format!("rtsp_negotiate: {err}")))?;
    let application = parameters.application.clone();
    let recovery = || {
        let mut peer = RecoveryPeer::from_host(lease.host);
        peer.app_id = application.id;
        peer
    };
    cancelled(cancel)?;
    (request.on_progress)("正在等待远端画面…");
    let mut session = player.launch(
        &parameters,
        &pipe,
        live,
        request.auto_reconnect,
        settings.extras.virtual_file_drag,
        request.unlock_profile,
    )?;
    let foundation = (lease.id.is_empty() && lease.port == 0)
        .then(|| microphone::foundation::Session::new(parameters.ri_key, parameters.ri_key_id as u32));
    drop(parameters);
    let startup = match session.startup(&mut pipe, cancel, request.on_progress) {
        Ok(outcome) => outcome,
        Err(err)
            if settings.video_codec != "H.264"
                && (err.contains("0xC00D5212") || err.contains("未找到合适的转换")) =>
        {
            log_session_failure(
                cancel,
                &session_id,
                started,
                "connect.frame",
                format!("codec_fallback_h264: {err}"),
            );
            (request.on_progress)("当前电脑缺少该编码解码器，正在自动切换 H.264 重连…");
            drop(foundation);
            drop(session);
            return Ok(PlaybackEnd::FallbackH264);
        }
        Err(err) => {
            log_session_failure(
                cancel,
                &session_id,
                started,
                "connect.frame",
                format!("startup_frame: {err}"),
            );
            return Err(err);
        }
    };
    if matches!(startup, StartOutcome::Interrupted) {
        let last_err = session.last_error();
        let detail = match last_err.as_deref() {
            Some(err) => format!("startup_interrupted: {err}"),
            None => "startup_interrupted".into(),
        };
        log_session_failure(cancel, &session_id, started, "connect.frame", detail);
        return if request.auto_reconnect {
            Ok(PlaybackEnd::Interrupted(recovery()))
        } else {
            Err("远端连接在显示首帧前中断。".into())
        };
    }
    crate::settings::record_event_detail("app.event", format!("{session_id} ms={} stream_connected", started.elapsed().as_millis()));
    if let Some(control) = reconfigure {
        control.set_ready(true);
    }
    (request.on_progress)("串流已连接。");

    let stopped = AtomicBool::new(false);
    thread::scope(|scope| {
        let stop = &stopped;
        let file_route = request.invite.and_then(|invite| invite.file_route);
        let clipboard_privacy_filter = settings.extras.clipboard_privacy_filter;
        let virtual_file_drag = settings.extras.virtual_file_drag;
        let clipboard_thread = (settings.share_clipboard && !lease.id.is_empty()).then(|| {
            scope.spawn(move || {
                clipboard::sync(
                    lease,
                    prompts,
                    stop,
                    clipboard_privacy_filter,
                    file_route,
                    virtual_file_drag,
                )
            })
        });
        let profile_id = request.unlock_profile;
        let control_thread = scope.spawn(move || {
            control(
                pipe,
                lease,
                live,
                settings,
                profile_id,
                file_route,
                foundation.as_ref(),
                prompts,
                stop,
            )
        });
        if let Ok(host_id) = Uuid::parse_str(lease.host.host_id()) {
            (request.on_frame)(application.clone(), host_id);
        }
        let result = loop {
            if cancel.load(Ordering::Acquire) {
                stopped.store(true, Ordering::Release);
                let _ = session.stop();
                break Err(CANCELLED.into());
            }
            match session.poll() {
                Ok(Some(exit)) if exit.success() => break Ok(PlaybackEnd::Closed),
                Ok(Some(exit)) if request.auto_reconnect && exit.code() == Some(10) => {
                    let last_err = session.last_error();
                    let detail = match last_err.as_deref() {
                        Some(err) => format!("player_interrupted: {exit} ({err})"),
                        None => format!("player_interrupted: {exit}"),
                    };
                    log_session_failure(cancel, &session_id, started, "connect.ended", detail);
                    break Ok(PlaybackEnd::Interrupted(recovery()));
                }
                Ok(Some(exit)) => {
                    let last_err = session.last_error();
                    let detail = match last_err.as_deref() {
                        Some(err) => format!("player_exit: {exit} ({err})"),
                        None => format!("player_exit: {exit}"),
                    };
                    log_session_failure(cancel, &session_id, started, "connect.ended", detail);
                    break Err(match last_err {
                        Some(ref err) if err.contains("0xC00D5212") || err.contains("未找到合适的转换") => {
                            format!("当前电脑缺少所选视频编码（HEVC/AV1）的系统解码器，请在设置中切换为 H.264 后重试。（{err}）")
                        }
                        Some(err) => format!("播放器异常退出（{exit}：{err}）。"),
                        None => format!("播放器异常退出（{exit}）。"),
                    });
                }
                Ok(None) => {
                    if reconfigure.is_some_and(ReconfigureControl::is_requested) {
                        stopped.store(true, Ordering::Release);
                        break session.stop().map(|()| PlaybackEnd::Reconfigure(recovery()));
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                Err(error) => break Err(error),
            }
        };
        if let Some(control) = reconfigure {
            control.set_ready(false);
        }
        stopped.store(true, Ordering::Release);
        match control_thread.join() {
            Ok(Ok(())) => {}
            Ok(Err(err)) if err == CANCELLED => {}
            Ok(Err(err)) => {
                log_session_failure(cancel, &session_id, started, "connect.control", format!("control_thread: {err}"));
            }
            Err(_) => {
                log_session_failure(cancel, &session_id, started, "connect.control", "control_thread panicked");
            }
        }
        if let Some(clipboard_thread) = clipboard_thread {
            let _ = clipboard_thread.join();
        }
        result
    })
}

#[allow(clippy::too_many_arguments)]
fn control(
    mut pipe: EnginePipe,
    lease: &Lease<'_>,
    live: bool,
    settings: &StreamSettings,
    profile_id: Option<Uuid>,
    file_route: Option<crate::native_files::FileRoute>,
    foundation: Option<&microphone::foundation::Session>,
    prompts: &PromptBridge<'_>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    pipe.send(
        &json!({ "protocolVersion": 1, "command": "setContentAdaptive", "value": u8::from(settings.extras.content_adaptive) }),
        cancel,
    )?;
    let mut coordinator = live.then(|| live::Coordinator::new(lease, profile_id));
    let stop_probing = AtomicBool::new(false);
    let demand_confirmed = AtomicBool::new(false);
    thread::scope(|scope| {
        let (events, microphone_updates) = std::sync::mpsc::channel::<(&'static str, String)>();
        let (demand_events, demand_updates) = mpsc::channel();
        let confirmed = &demand_confirmed;
        // The USB recording endpoint appears only after a manual share attaches it.
        // Until then Windows can only report demand for the existing WASAPI endpoint.
        if settings.extras.auto_microphone_on_demand && settings.extras.microphone_backend != "usbip" && !lease.id.is_empty() {
            let stop = &stop_probing;
            scope.spawn(move || microphone::demand::poll(lease, demand_events, confirmed, stop));
        }
        let companion_mic_available = lease.port != 0;
        let start_microphone = |automatic: bool, port: Option<u16>| {
            let stop = Arc::new(AtomicBool::new(false));
            let stop_capture = Arc::clone(&stop);
            let events = events.clone();
            let foundation_arg = (!companion_mic_available).then_some(foundation).flatten().zip(port);
            scope.spawn(move || {
                let result = microphone::run(
                    lease,
                    &stop_capture,
                    automatic.then_some(confirmed),
                    foundation_arg,
                    &settings.extras.microphone_backend,
                    |device| {
                        let detail = if foundation_arg.is_some() {
                            "正在发送麦克风音频（Sunshine 未提供接收回执）".into()
                        } else if device.is_empty() {
                            "麦克风正在共享".into()
                        } else {
                            format!("麦克风正在共享 · {device}")
                        };
                        let _ = events.send(("on", detail));
                    },
                );
                let update = match result {
                    Ok(()) => ("off", String::new()),
                    Err(error) => ("failed", error.message().into()),
                };
                let _ = events.send(update);
            });
            (stop, automatic)
        };
        let mut active: Option<(Arc<AtomicBool>, bool)> = None;
        let mut pending_enable: Option<Option<u16>> = None;
        let mut demand = microphone::demand::Demand::default();
        let result = (|| loop {
            cancelled(cancel)?;
            while let Ok((state, detail)) = microphone_updates.try_recv() {
                if state == "on"
                    && active
                        .as_ref()
                        .is_some_and(|(stop, _)| stop.load(Ordering::Acquire))
                {
                    continue;
                }
                if state == "failed" {
                    demand.suppress();
                }
                if matches!(state, "off" | "failed") {
                    active = None;
                    if let Some(port) = pending_enable.take() {
                        if state == "failed" {
                            send_microphone_status(&mut pipe, state, &detail, cancel)?;
                        }
                        if companion_mic_available
                            || (foundation.is_some() && port.is_some_and(|port| port != 0))
                        {
                            send_microphone_status(&mut pipe, "starting", "正在开启麦克风", cancel)?;
                            active = Some(start_microphone(false, port));
                        } else {
                            send_microphone_status(
                                &mut pipe,
                                "failed",
                                "当前主机会话不支持麦克风回传。",
                                cancel,
                            )?;
                        }
                        continue;
                    }
                }
                send_microphone_status(&mut pipe, state, &detail, cancel)?;
            }
            match pipe.read()? {
                ReadStatus::Pending => {
                    for update in demand_updates.try_iter() {
                        demand.update(update);
                        if let Some((stop, true)) = &active {
                            if !demand.wants_capture() {
                                stop.store(true, Ordering::Release);
                            }
                        }
                    }
                    if demand.wants_capture()
                        && active.is_none()
                        && confirmed.load(Ordering::Acquire)
                    {
                        send_microphone_status(&mut pipe, "starting", "正在开启麦克风", cancel)?;
                        active = Some(start_microphone(true, None));
                    }
                    wait(cancel, Duration::from_millis(25))?;
                }
                ReadStatus::Closed => return Ok(()),
                ReadStatus::Line(line) => {
                    let line = Zeroizing::new(line);
                    let message: Telemetry = serde_json::from_slice(&line)
                        .map_err(|_| "播放器返回了无效的串流控制事件。")?;
                    if message.protocol_version != 1 {
                        return Err("播放器的串流控制协议版本不受支持。".into());
                    }
                    match message.microphone_requested {
                        Some(true)
                            if active
                                .as_ref()
                                .is_some_and(|(stop, _)| stop.load(Ordering::Acquire)) =>
                        {
                            pending_enable = Some(message.microphone_port);
                        }
                        Some(true) if active.is_some() => {
                            pending_enable = None;
                        }
                        Some(true) if companion_mic_available || (foundation.is_some() && message.microphone_port.is_some_and(|port| port != 0)) => {
                            pending_enable = None;
                            active = Some(start_microphone(false, message.microphone_port));
                        }
                        Some(true) => {
                            pending_enable = None;
                            send_microphone_status(
                                &mut pipe,
                                "failed",
                                "当前主机会话不支持麦克风回传。",
                                cancel,
                            )?;
                        }
                        Some(false) => {
                            pending_enable = None;
                            demand.suppress();
                            if let Some((stop, _)) = &active {
                                stop.store(true, Ordering::Release);
                            } else {
                                send_microphone_status(&mut pipe, "off", "", cancel)?;
                            }
                        }
                        _ => {}
                    }
                    if message.open_file_transfer {
                        prompts.notify("open_file_transfer", lease.host.host_id());
                    }
                    if message.open_unlock_screen {
                        prompts.notify("open_unlock_screen", lease.host.host_id());
                    }
                    if let Some(ref requested_codec) = message.switch_video_codec {
                        if let Some(codec) = normalize_switch_codec(requested_codec) {
                            prompts.notify_switch_codec(lease.host.host_id(), codec);
                        }
                    }
                    if let Some(dropped) = message.send_dropped_files {
                        let paths: Vec<std::path::PathBuf> = dropped
                            .paths
                            .into_iter()
                            .filter(|p| !p.trim().is_empty())
                            .map(std::path::PathBuf::from)
                            .collect();
                        if !paths.is_empty() && lease.port != 0 {
                            let drop_nx = dropped.drop_nx;
                            let drop_ny = dropped.drop_ny;
                            scope.spawn(move || {
                                let send_result = crate::native_files::send_dropped_files_on(
                                    lease.host,
                                    lease.port,
                                    file_route,
                                    &paths,
                                    drop_nx,
                                    drop_ny,
                                    cancel,
                                    |_progress| {},
                                );
                                match send_result {
                                    Ok(acks) => {
                                        let count = acks.len().max(paths.len());
                                        let dest_label = acks
                                            .first()
                                            .map(|a| match a.target_kind.as_str() {
                                                "desktop" => "远端桌面",
                                                "explorer_folder" => "远端当前文件夹",
                                                "inbox_with_clipboard" => "远端接收目录（已复制，可 Ctrl+V）",
                                                _ => "远端接收目录",
                                            })
                                            .unwrap_or("远端主机");
                                        prompts.notify_toast(&format!(
                                            "已拖入 {count} 个文件至{dest_label}"
                                        ));
                                    }
                                    Err(err) => {
                                        eprintln!(
                                            "[piulink-client] WARN: direct drop file transfer failed: {err}"
                                        );
                                        prompts.notify_toast(&format!("拖入文件失败：{err}"));
                                    }
                                }
                                cleanup_staged_drop_paths(&paths);
                            });
                        } else if !paths.is_empty() {
                            let notice = "远端文件传输端口尚未就绪，暂无法拖入发送";
                            let _ = send_toast_notice(&mut pipe, notice, cancel);
                            prompts.notify_toast(notice);
                            cleanup_staged_drop_paths(&paths);
                        }
                    }
                    if message.request_drag_out && settings.extras.virtual_file_drag && lease.port != 0 {
                        scope.spawn(move || {
                            match crate::native_files::virtual_drag_bridge::request_remote_drag_out(
                                lease.host,
                                lease.port,
                                cancel,
                            ) {
                                Ok(files) if !files.is_empty() => {
                                    let count = files.len();
                                    match crate::native_files::virtual_drag_bridge::start_remote_drag_out(
                                        true,
                                        lease.host.clone(),
                                        lease.port,
                                        &files,
                                    ) {
                                        Ok(handle) => {
                                            let mut outcome = None;
                                            while !cancel.load(Ordering::Acquire) {
                                                if let Some(res) = handle.try_take_outcome() {
                                                    outcome = Some(res);
                                                    break;
                                                }
                                                if handle.is_finished() {
                                                    outcome = handle.try_take_outcome();
                                                    break;
                                                }
                                                std::thread::sleep(Duration::from_millis(40));
                                            }
                                            if cancel.load(Ordering::Acquire) {
                                                handle.cancel();
                                            }
                                            match outcome {
                                                Some(Ok(piulink_file_transfer::virtual_drag::VirtualFileDragOutcome::DroppedCopy)) => {
                                                    prompts.notify_toast(&format!(
                                                        "已从远端拖出 {count} 个文件"
                                                    ));
                                                }
                                                Some(Err(err)) => {
                                                    eprintln!(
                                                        "[piulink-client] WARN: virtual drag-out failed: {err}"
                                                    );
                                                }
                                                _ => {}
                                            }
                                        }
                                        Err(err) => {
                                            eprintln!(
                                                "[piulink-client] WARN: virtual drag-out start failed: {err}"
                                            );
                                            prompts.notify_toast(&format!(
                                                "拖出远端文件失败：{err}"
                                            ));
                                        }
                                    }
                                }
                                Ok(_) => {}
                                Err(err) => {
                                    eprintln!(
                                        "[piulink-client] WARN: remote drag-out query failed: {err}"
                                    );
                                }
                            }
                        });
                    }
                    if let Some(coordinator) = &mut coordinator {
                        if let Some(auto_fit) = message.auto_fit_stream {
                            coordinator.handle_auto_fit(
                                &mut pipe,
                                auto_fit.width,
                                auto_fit.height,
                                auto_fit.client_dpi_percent,
                                auto_fit.fullscreen,
                                cancel,
                            )?;
                        }
                        if let Some(scale_percent) = message.remote_display_scale {
                            coordinator.handle_display_scale(&mut pipe, scale_percent, cancel)?;
                        }
                        coordinator.handle(
                            &mut pipe,
                            message.display_mode_request,
                            message.display_menu_supported,
                            cancel,
                        )?;
                    }
                }
            }
        })();
        stop_probing.store(true, Ordering::Release);
        if let Some((stop, _)) = active {
            stop.store(true, Ordering::Release);
        }
        result
    })
}

fn send_microphone_status(
    pipe: &mut EnginePipe,
    state: &str,
    detail: &str,
    cancel: &AtomicBool,
) -> Result<(), String> {
    pipe.send(
        &json!({
            "protocolVersion": 1,
            "command": "microphoneStatus",
            "microphoneState": state,
            "microphoneDetail": detail,
        }),
        cancel,
    )
}

fn send_toast_notice(
    pipe: &mut EnginePipe,
    message: &str,
    cancel: &AtomicBool,
) -> Result<(), String> {
    pipe.send(
        &json!({
            "protocolVersion": 1,
            "command": "toastNotice",
            "toastMessage": message,
        }),
        cancel,
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AutoFitStreamRequest {
    width: u32,
    height: u32,
    #[serde(default = "default_dpi_percent")]
    client_dpi_percent: u16,
    #[serde(default)]
    fullscreen: bool,
}

fn default_dpi_percent() -> u16 {
    100
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DroppedFilesTelemetry {
    paths: Vec<String>,
    #[serde(default = "default_drop_coord")]
    drop_nx: f32,
    #[serde(default = "default_drop_coord")]
    drop_ny: f32,
}

fn default_drop_coord() -> f32 {
    -1.0
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Telemetry {
    protocol_version: u8,
    #[serde(default)]
    display_mode_request: i32,
    #[serde(default)]
    display_menu_supported: bool,
    microphone_requested: Option<bool>,
    microphone_port: Option<u16>,
    #[serde(default)]
    open_file_transfer: bool,
    #[serde(default)]
    open_unlock_screen: bool,
    #[serde(default)]
    switch_video_codec: Option<String>,
    #[serde(default)]
    auto_fit_stream: Option<AutoFitStreamRequest>,
    #[serde(default)]
    remote_display_scale: Option<u16>,
    #[serde(default)]
    send_dropped_files: Option<DroppedFilesTelemetry>,
    #[serde(default)]
    request_drag_out: bool,
}

fn normalize_switch_codec(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "h.264" | "h264" | "avc" => Some("H.264"),
        "hevc" | "h265" | "h.265" => Some("HEVC"),
        "av1" => Some("AV1"),
        _ => None,
    }
}

fn cleanup_staged_drop_paths(paths: &[std::path::PathBuf]) {
    let temp_root = std::env::temp_dir();
    let mut cleaned = std::collections::HashSet::new();
    for p in paths {
        if let Ok(rel) = p.strip_prefix(&temp_root) {
            if let Some(first) = rel.components().next() {
                let seg = first.as_os_str().to_string_lossy();
                if seg.starts_with("piulink-drop-stage-") {
                    let stage_dir = temp_root.join(first.as_os_str());
                    if cleaned.insert(stage_dir.clone()) {
                        let _ = std::fs::remove_dir_all(&stage_dir);
                    }
                }
            }
        }
    }
}

fn cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err(CANCELLED.into())
    } else {
        Ok(())
    }
}

fn next_session_id() -> String {
    let id = Uuid::new_v4().as_u128() as u32;
    format!("s_{id:08x}")
}

fn log_session_failure(
    cancel: &AtomicBool,
    session_id: &str,
    started: Instant,
    code: &str,
    detail: impl AsRef<str>,
) {
    if !cancel.load(Ordering::Acquire) {
        let ms = started.elapsed().as_millis();
        crate::settings::record_event_detail(
            code,
            format!("{session_id} ms={ms} {}", detail.as_ref()),
        );
    }
}

pub(crate) fn wait(cancel: &AtomicBool, duration: Duration) -> Result<(), String> {
    let end = Instant::now() + duration;
    loop {
        cancelled(cancel)?;
        let remaining = end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        thread::sleep(remaining.min(Duration::from_millis(50)));
    }
}
