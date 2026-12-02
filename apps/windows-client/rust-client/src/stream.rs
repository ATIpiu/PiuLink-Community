mod access;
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
    commands::{Answer, Prompt, Reply, StreamSettings},
    native_session::{stream_advertisement, PairedHost},
};
use serde::Deserialize;
use serde_json::json;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub(crate) use access::remember_paired_host;
use display::{Inventory, Lease, Mode, COMPANION_PORT};
use pipe::{EnginePipe, ReadStatus};
use player::Player;

const CANCELLED: &str = "串流操作已取消。";

#[derive(Clone, Copy)]
pub(crate) struct InviteAccess<'a> {
    pub host_id: Uuid,
    pub host_key: Option<&'a str>,
    pub secret: Option<&'a str>,
    pub companion_port: Option<u16>,
}

impl<'a> InviteAccess<'a> {
    pub fn from_route(route: &'a crate::invite::Route) -> Self {
        Self {
            host_id: route.host_id(),
            host_key: route.host_key(),
            secret: route.access_secret(),
            companion_port: None,
        }
    }
}

pub(crate) fn display_inventory(address: &str, cancel: &AtomicBool) -> Result<Inventory, String> {
    Inventory::read(
        &PairedHost::discover_cancellable(address, Some(cancel))?,
        COMPANION_PORT,
        Instant::now() + Duration::from_secs(15),
        cancel,
    )
}

pub(crate) struct StreamRequest<'a> {
    pub address: &'a str,
    pub app: &'a str,
    pub display: Option<&'a str>,
    pub settings: &'a StreamSettings,
    pub privacy: bool,
    pub label: Option<&'a str>,
    pub invite: Option<InviteAccess<'a>>,
}

type PromptSender<'a> = dyn Fn(Prompt, mpsc::Sender<Answer>) + Send + Sync + 'a;

struct PromptBridge<'a> {
    send: &'a PromptSender<'a>,
    sequence: AtomicU64,
}

impl PromptBridge<'_> {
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
    let prompts = PromptBridge {
        send: &prompt,
        sequence: AtomicU64::new(1),
    };
    let result = run_stream(request, cancel, &prompts);
    if cancel.load(Ordering::Acquire) {
        return Ok(Reply::Cancelled);
    }
    result.map(|()| Reply::StreamClosed)
}

fn run_stream(
    request: StreamRequest<'_>,
    cancel: &AtomicBool,
    prompts: &PromptBridge<'_>,
) -> Result<(), String> {
    cancelled(cancel)?;
    let app = request.app.trim();
    if app.is_empty()
        || app.starts_with('-')
        || app.contains(['\0', '\r', '\n'])
        || app.len() > 1024
    {
        return Err("请选择有效的远端应用。".into());
    }
    let mode = Mode::parse(request.settings)?;
    request.settings.extras.validate()?;
    if !matches!(
        request.settings.video_codec.as_str(),
        "auto" | "H.264" | "HEVC" | "AV1"
    ) || !matches!(
        request.settings.display_mode.as_str(),
        "fullscreen" | "windowed" | "borderless"
    ) || !matches!(
        request.settings.audio_configuration.as_str(),
        "stereo" | "5.1-surround" | "7.1-surround"
    ) || !matches!(
        request.settings.auto_bitrate_preference.as_str(),
        "balanced" | "stable" | "quality"
    ) {
        return Err("画面模式、编码或声道设置无效。".into());
    }
    let address = crate::devices::Endpoint::parse(request.address)?.moonlight_target();
    let player = Player::find()?;
    let label = request.label.unwrap_or(&address);
    let announcement =
        stream_advertisement(&address).inspect_err(|_| log_failure(cancel, "connect.host"))?;
    let port = request
        .invite
        .and_then(|invite| invite.companion_port)
        .unwrap_or(COMPANION_PORT);
    let permit = access::authorize(&announcement, port, request.invite, label, prompts, cancel)
        .inspect_err(|_| log_failure(cancel, "connect.auth"))?;
    cancelled(cancel)?;
    let host = PairedHost::from_advertisement(&announcement)
        .inspect_err(|_| log_failure(cancel, "connect.pair"))?;
    let inventory = Inventory::read(
        &host,
        port,
        Instant::now() + Duration::from_secs(15),
        cancel,
    )
    .inspect_err(|_| log_failure(cancel, "connect.control"))?;
    let lease = Lease::prepare(
        &host,
        port,
        &inventory,
        request.display,
        mode,
        request.settings,
        request.privacy,
        permit.as_deref().map(String::as_str),
        cancel,
    )
    .inspect_err(|_| log_failure(cancel, "connect.control"))?;
    drop(permit);
    let outcome = playback(
        &player,
        &lease,
        &address,
        app,
        request.settings,
        mode,
        label,
        inventory.live(),
        prompts,
        cancel,
    );
    let released = lease.finish();
    match (outcome, released) {
        (Ok(()), Err(_)) => {
            log_failure(cancel, "connect.control");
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
    settings: &StreamSettings,
    mode: Mode,
    label: &str,
    live: bool,
    prompts: &PromptBridge<'_>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let pipe = EnginePipe::new()?;
    let parameters =
        launch::negotiate(lease, endpoint, app, settings, mode, label, prompts, cancel)
            .inspect_err(|_| log_failure(cancel, "connect.rtsp"))?;
    cancelled(cancel)?;
    let mut session = player.launch(&parameters, &pipe, live)?;
    drop(parameters);
    session
        .startup(&pipe, cancel)
        .inspect_err(|_| log_failure(cancel, "connect.frame"))?;
    crate::settings::record_event("app.event");

    let stopped = AtomicBool::new(false);
    thread::scope(|scope| {
        let stop = &stopped;
        let clipboard_thread = settings
            .share_clipboard
            .then(|| scope.spawn(|| clipboard::sync(lease, prompts, stop)));
        let control_thread = scope.spawn(move || control(pipe, lease, live, settings, stop));
        let result = loop {
            if cancel.load(Ordering::Acquire) {
                session.stop();
                break Err(CANCELLED.into());
            }
            match session.poll() {
                Ok(Some(exit)) if exit.success() => break Ok(()),
                Ok(Some(exit)) => {
                    log_failure(cancel, "connect.ended");
                    break Err(format!("播放器异常退出（{exit}）。"));
                }
                Ok(None) => thread::sleep(Duration::from_millis(50)),
                Err(error) => break Err(error),
            }
        };
        stopped.store(true, Ordering::Release);
        let _ = control_thread.join();
        if let Some(clipboard_thread) = clipboard_thread {
            let _ = clipboard_thread.join();
        }
        result
    })
}

fn control(
    mut pipe: EnginePipe,
    lease: &Lease<'_>,
    live: bool,
    settings: &StreamSettings,
    cancel: &AtomicBool,
) -> Result<(), String> {
    pipe.send(
        &json!({ "protocolVersion": 1, "command": "setContentAdaptive", "value": u8::from(settings.extras.content_adaptive) }),
        cancel,
    )?;
    let mut coordinator = live.then(|| live::Coordinator::new(lease));
    thread::scope(|scope| {
        let (events, microphone_updates) = std::sync::mpsc::channel::<(&'static str, String)>();
        let mut active: Option<Arc<AtomicBool>> = None;
        let result = (|| loop {
            cancelled(cancel)?;
            while let Ok((state, detail)) = microphone_updates.try_recv() {
                if state == "on"
                    && active
                        .as_ref()
                        .is_some_and(|stop| stop.load(Ordering::Acquire))
                {
                    continue;
                }
                if matches!(state, "off" | "failed") {
                    active = None;
                }
                send_microphone_status(&mut pipe, state, &detail, cancel)?;
            }
            match pipe.read()? {
                ReadStatus::Pending => wait(cancel, Duration::from_millis(25))?,
                ReadStatus::Closed => return Ok(()),
                ReadStatus::Line(line) => {
                    let line = Zeroizing::new(line);
                    let message: Telemetry = serde_json::from_slice(&line)
                        .map_err(|_| "播放器返回了无效的串流控制事件。")?;
                    if message.protocol_version != 1 {
                        return Err("播放器的串流控制协议版本不受支持。".into());
                    }
                    match message.microphone_requested {
                        Some(true) if active.is_none() && !lease.id.is_empty() => {
                            let stop = Arc::new(AtomicBool::new(false));
                            active = Some(stop.clone());
                            let events = events.clone();
                            scope.spawn(move || {
                                let result = microphone::run(lease, &stop, |device| {
                                    let detail = if device.is_empty() {
                                        "麦克风正在共享".into()
                                    } else {
                                        format!("麦克风正在共享 · {device}")
                                    };
                                    let _ = events.send(("on", detail));
                                });
                                let update = match result {
                                    Ok(()) => ("off", String::new()),
                                    Err(error) => ("failed", error.message().into()),
                                };
                                let _ = events.send(update);
                            });
                        }
                        Some(true) if lease.id.is_empty() => send_microphone_status(
                            &mut pipe,
                            "failed",
                            "当前主机会话不支持麦克风回传。",
                            cancel,
                        )?,
                        Some(false) => {
                            if let Some(stop) = &active {
                                stop.store(true, Ordering::Release);
                            } else {
                                send_microphone_status(&mut pipe, "off", "", cancel)?;
                            }
                        }
                        _ => {}
                    }
                    if let Some(coordinator) = &mut coordinator {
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
        if let Some(stop) = active {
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Telemetry {
    protocol_version: u8,
    #[serde(default)]
    display_mode_request: i32,
    #[serde(default)]
    display_menu_supported: bool,
    microphone_requested: Option<bool>,
}

fn cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err(CANCELLED.into())
    } else {
        Ok(())
    }
}

fn log_failure(cancel: &AtomicBool, code: &str) {
    if !cancel.load(Ordering::Acquire) {
        crate::settings::record_event(code);
    }
}

fn wait(cancel: &AtomicBool, duration: Duration) -> Result<(), String> {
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
