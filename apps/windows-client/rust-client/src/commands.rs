use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: Option<String>,
    pub name: String,
    pub address: String,
    pub stream_settings: Option<StreamSettings>,
    pub display_id: Option<String>,
    #[serde(deserialize_with = "optional_metadata", default)]
    pub created_at: Option<String>,
    #[serde(deserialize_with = "optional_metadata", default)]
    pub last_connected_at: Option<String>,
    #[serde(deserialize_with = "optional_metadata", default)]
    pub recent_applications: Option<Vec<String>>,
    #[serde(deserialize_with = "optional_metadata", default)]
    pub recent_apps: Option<Vec<Application>>,
    #[serde(deserialize_with = "optional_metadata", default)]
    pub favorite_apps: Option<BTreeMap<String, BTreeSet<u32>>>,
    #[serde(default)]
    pub has_unlock_credential: bool,
    #[serde(default)]
    pub custom_name: bool,
}

fn optional_metadata<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Ok(serde_json::from_value(serde_json::Value::deserialize(deserializer)?).ok())
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Application {
    pub id: Option<u32>,
    pub name: String,
}

impl Device {
    pub fn target(&self) -> &str {
        self.id.as_deref().unwrap_or(&self.address)
    }
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamSettings {
    pub resolution: String,
    pub frames_per_second: u16,
    pub bitrate_kbps: u32,
    pub auto_bitrate: bool,
    pub auto_bitrate_preference: String,
    pub video_codec: String,
    pub display_mode: String,
    pub audio_configuration: String,
    pub enable_hdr: bool,
    pub desktop_mouse_mode: bool,
    pub play_audio_on_host: bool,
    pub enable_vsync: bool,
    pub share_clipboard: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub display_uninitialized: bool,
    #[serde(default)]
    pub key_map_preset: String,
    #[serde(default)]
    pub key_mappings: Vec<crate::key_mapping::KeyMappingRule>,
    #[serde(flatten)]
    pub extras: crate::profile_settings::StreamExtras,
}

impl Default for StreamSettings {
    fn default() -> Self {
        Self {
            resolution: "1920x1080".into(),
            frames_per_second: 60,
            bitrate_kbps: 35_000,
            auto_bitrate: true,
            auto_bitrate_preference: "balanced".into(),
            video_codec: "auto".into(),
            display_mode: "fullscreen".into(),
            audio_configuration: "stereo".into(),
            enable_hdr: false,
            desktop_mouse_mode: true,
            play_audio_on_host: false,
            enable_vsync: false,
            share_clipboard: true,
            display_uninitialized: false,
            key_map_preset: String::new(),
            key_mappings: Vec::new(),
            extras: crate::profile_settings::StreamExtras::default(),
        }
    }
}

#[derive(Deserialize, Serialize, Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "camelCase")]
pub struct DisplayMode {
    pub width: u32,
    pub height: u32,
    pub fps: u16,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Display {
    pub device_id: String,
    pub name: String,
    pub is_primary: bool,
    pub is_virtual: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_exclusive_capture: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<DisplayMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale_percent: Option<u16>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scale_options: Vec<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_window_gathering: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_display_scaling: Option<bool>,
}

pub enum Action {
    LoadDevices,
    Discover,
    Save(String, String),
    #[cfg(windows)]
    Edit(String, String, String),
    SetUnlockCredential {
        id: String,
        credential: Option<zeroize::Zeroizing<String>>,
    },
    UnlockRemote {
        id: String,
        credential: zeroize::Zeroizing<String>,
        save: bool,
    },
    Configure(String, StreamSettings, Option<String>),
    SetAppFavorite {
        profile: uuid::Uuid,
        host_id: String,
        app_id: u32,
        favorite: bool,
    },
    Remove(String),
    Apps(String),
    Displays(String),
    Stream {
        target: String,
        app: String,
        app_id: Option<u32>,
        route_id: Option<uuid::Uuid>,
        display: Option<String>,
        settings: StreamSettings,
        privacy: bool,
        initial_password: Option<Zeroizing<String>>,
        reconfigure_from: Option<crate::stream::RecoveryPeer>,
        reconfigure: Arc<crate::stream::ReconfigureControl>,
    },
    Wake(String),
    Quit(String),
}

pub enum Reply {
    Devices(Vec<Device>),
    Discovered(Vec<Device>),
    Saved(Device),
    Configured(Device),
    Removed,
    Apps {
        host_id: String,
        items: Vec<Application>,
    },
    AppFavoriteSaved {
        device: Device,
        favorite: bool,
    },
    Displays(Vec<Display>),
    RemoteUnlock(String),
    StreamClosed,
    StreamRouteUnavailable(String),
    StreamInterrupted(crate::stream::RecoveryPeer),
    StreamReadyToReconfigure(crate::stream::RecoveryPeer),
    Woken,
    ClosedRemoteApp,
    Cancelled,
}

#[derive(Deserialize)]
pub struct Prompt {
    #[serde(skip)]
    pub clipboard_privacy_filter: Option<bool>,
    pub id: u64,
    pub kind: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub status: String,
    pub sequence: Option<u32>,
    pub text: Option<String>,
}

#[derive(Serialize)]
pub struct Answer {
    pub id: u64,
    pub decision: &'static str,
    pub password: Option<String>,
    pub sequence: Option<u32>,
    pub text: Option<String>,
    pub applied: bool,
}

impl Drop for Answer {
    fn drop(&mut self) {
        self.password.zeroize();
        self.text.zeroize();
    }
}

pub struct Backend;

impl Backend {
    pub fn call(
        action: Action,
        cancelled: &AtomicBool,
        prompt: impl Fn(Prompt, mpsc::Sender<Answer>) + Send + Sync,
    ) -> Result<Reply, String> {
        Self::call_with_status(action, cancelled, prompt, |_| {}, |_| {})
    }

    pub fn call_with_status(
        action: Action,
        cancelled: &AtomicBool,
        prompt: impl Fn(Prompt, mpsc::Sender<Answer>) + Send + Sync,
        status: impl Fn(String),
        activity: impl Fn(Device),
    ) -> Result<Reply, String> {
        use crate::{devices, invite, native_session};
        match &action {
            Action::LoadDevices
            | Action::Discover
            | Action::Configure(..)
            | Action::SetAppFavorite { .. }
            | Action::Remove(..)
            | Action::Wake(..) => return devices::handle(action, cancelled),
            Action::Edit(id, name, address) => return devices::edit(id, name, address, cancelled),
            Action::Save(name, address) => {
                return if address.contains("://") {
                    let route = invite::resolve(address, "", cancelled)?;
                    devices::save_invite_route(name, address, &route, cancelled)
                } else {
                    devices::save(name, address, cancelled).map_err(devices::SaveError::message)
                };
            }
            Action::SetUnlockCredential { id, credential } => {
                return devices::set_unlock_credential(
                    id,
                    credential.as_deref().map(String::as_str),
                    cancelled,
                );
            }
            Action::UnlockRemote {
                id,
                credential,
                save,
            } => {
                let target = devices::profile_target_by_id(id);
                if credential.is_empty() && *save {
                    return Err("解锁密码不能为空。".into());
                }
                if *save {
                    devices::set_unlock_credential(id, Some(credential.as_str()), cancelled)?;
                }
                let route = devices::routes::resolve_for_stream(&target, cancelled)?;
                let companion_port = route
                    .tunnel
                    .as_ref()
                    .and_then(crate::invite::Route::forwarded_companion_port)
                    .unwrap_or(0);
                let send_unlock = |peer: &native_session::PairedHost| -> Result<String, String> {
                    if credential.is_empty() {
                        let profile_id = id
                            .parse::<uuid::Uuid>()
                            .map_err(|_| "设备 ID 无效，无法读取已保存的解锁密码。".to_owned())?;
                        let host_id = peer
                            .host_id()
                            .parse::<uuid::Uuid>()
                            .map_err(|_| "无法识别远端主机身份，请手动输入密码解锁。".to_owned())?;
                        let saved = devices::unlock_store::load(
                            profile_id,
                            host_id,
                            peer.pinned_host_fingerprint(),
                        )?
                        .ok_or_else(|| {
                            "未找到与当前主机匹配的已保存解锁密码，请重新输入系统登录密码或 PIN。"
                                .to_owned()
                        })?;
                        peer.trigger_remote_unlock(saved.as_str(), companion_port, Some(cancelled))
                    } else {
                        peer.trigger_remote_unlock(
                            credential.as_str(),
                            companion_port,
                            Some(cancelled),
                        )
                    }
                };
                let outcome = match &route.paired_peer {
                    Some(peer) => send_unlock(peer)?,
                    None => {
                        let peer = native_session::PairedHost::discover_cancellable(
                            &route.address,
                            Some(cancelled),
                        )?;
                        send_unlock(&peer)?
                    }
                };
                return Ok(Reply::RemoteUnlock(outcome));
            }
            Action::Apps(target) => {
                let route = devices::routes::resolve_for_stream(target, cancelled)?;
                let read_catalog = |host: &native_session::PairedHost| {
                    native_session::paired_apps(host, cancelled).map(|items| Reply::Apps {
                        host_id: host.host_id().to_ascii_lowercase(),
                        items,
                    })
                };
                let learn_mac = |host: &native_session::PairedHost| {
                    if !devices::has_mac(target) {
                        if let Some(mac) = host.read_wake_mac(Some(cancelled)) {
                            devices::remember_mac(target, &mac, cancelled);
                        }
                    }
                };
                let catalog = match &route.paired_peer {
                    Some(peer) => read_catalog(peer).inspect(|_| learn_mac(peer)),
                    None => native_session::PairedHost::discover_cancellable(
                        &route.address,
                        Some(cancelled),
                    )
                    .and_then(|peer| read_catalog(&peer).inspect(|_| learn_mac(&peer))),
                };
                return if cancelled.load(Ordering::Acquire) {
                    Ok(Reply::Cancelled)
                } else {
                    catalog
                };
            }
            Action::Displays(target) | Action::Quit(target) => {
                let route = devices::routes::resolve_for_stream(target, cancelled)?;
                let forwarded = route
                    .tunnel
                    .as_ref()
                    .and_then(crate::invite::Route::forwarded_companion_port);
                let result = match &action {
                    Action::Displays(_) => {
                        let read_displays = |peer: &native_session::PairedHost| {
                            native_session::displays_from_peer(peer, forwarded, Some(cancelled))
                                .map(|displays| {
                                    Reply::Displays(
                                        displays.into_iter().map(Display::from).collect(),
                                    )
                                })
                        };
                        match &route.paired_peer {
                            Some(peer) => read_displays(peer),
                            None => native_session::PairedHost::discover_cancellable(
                                &route.address,
                                Some(cancelled),
                            )
                            .and_then(|peer| read_displays(&peer)),
                        }
                    }
                    _ => match &route.paired_peer {
                        Some(peer) => native_session::quit_peer(peer, cancelled)
                            .map(|()| Reply::ClosedRemoteApp),
                        None => native_session::quit(&route.address, cancelled)
                            .map(|()| Reply::ClosedRemoteApp),
                    },
                };
                return if cancelled.load(Ordering::Acquire) {
                    Ok(Reply::Cancelled)
                } else {
                    result
                };
            }
            Action::Stream {
                target,
                app,
                app_id,
                route_id,
                display,
                settings,
                privacy,
                initial_password,
                reconfigure_from,
                reconfigure,
            } => {
                let profile_id: Option<uuid::Uuid> = target.parse().ok();
                let device_label = devices::cli::hosts().ok().and_then(|list| {
                    list.into_iter()
                        .find(|d| {
                            d.id.eq_ignore_ascii_case(target)
                                || d.address.eq_ignore_ascii_case(target)
                                || d.name.eq_ignore_ascii_case(target)
                        })
                        .map(|d| d.name)
                        .filter(|n| !n.trim().is_empty())
                });
                let offer_history =
                    route_id.is_none() && profile_id.is_some() && reconfigure_from.is_none();
                let resolve = || match route_id {
                    Some(id) => {
                        devices::routes::resolve_explicit_for_stream(target, *id, cancelled)
                    }
                    None => devices::routes::resolve_for_stream(target, cancelled),
                };
                return run_stream_with_reconnect(
                    cancelled,
                    offer_history,
                    &status,
                    crate::stream::wait,
                    |is_reconnect| {
                        if is_reconnect {
                            crate::invite::invalidate_idle_tunnels();
                        }
                        resolve()
                    },
                    |route, is_reconnect, reconnect_to, connected_at| {
                        let result = crate::stream::run(
                            crate::stream::StreamRequest {
                                address: &route.address,
                                app,
                                app_id: reconnect_to
                                    .and_then(crate::stream::RecoveryPeer::app_id)
                                    .or(*app_id),
                                display: display.as_deref(),
                                settings,
                                privacy: *privacy,
                                label: device_label.as_deref(),
                                initial_password: initial_password
                                    .as_deref()
                                    .map(String::as_str)
                                    .filter(|_| !is_reconnect),
                                unlock_profile: profile_id,
                                invite: route
                                    .tunnel
                                    .as_ref()
                                    .map(crate::stream::InviteAccess::from_route),
                                auto_reconnect: true,
                                report_route_failure: offer_history || is_reconnect,
                                reconnect_to: reconnect_to.or(reconfigure_from.as_ref()),
                                expected_host: route.expected_host,
                                paired_route: route.paired_peer.as_ref(),
                                reconfigure: Some(reconfigure),
                                reconfigure_app_id: reconfigure_from
                                    .as_ref()
                                    .filter(|_| !is_reconnect)
                                    .and_then(crate::stream::RecoveryPeer::app_id),
                                on_progress: &|message| status(message.into()),
                                on_frame: &|app, host| {
                                    if let Ok(mut guard) = connected_at.lock() {
                                        guard.get_or_insert_with(Instant::now);
                                    }
                                    if let Some(profile) = profile_id {
                                        if let Ok(device) = devices::record_activity(
                                            profile,
                                            route.route_id,
                                            host,
                                            app,
                                            cancelled,
                                        ) {
                                            activity(device);
                                        }
                                    }
                                },
                            },
                            cancelled,
                            &prompt,
                        );
                        if matches!(result, Ok(Reply::StreamInterrupted(_) | Reply::StreamRouteUnavailable(_))) {
                            if let Some(invite) = &route.tunnel {
                                invite.retire_unreachable(cancelled);
                            }
                        }
                        result
                    },
                );
            }
        }
    }
}

const RECONNECT_DELAYS_SECS: [u64; 5] = [2, 4, 8, 12, 16];
const MIN_STABLE_CONNECT_DURATION: Duration = Duration::from_secs(15);

fn should_reset_reconnect_attempt(connected_at: Option<Instant>, now: Instant) -> bool {
    connected_at
        .is_some_and(|since| now.saturating_duration_since(since) >= MIN_STABLE_CONNECT_DURATION)
}

fn run_stream_with_reconnect<R>(
    cancelled: &AtomicBool,
    offer_history: bool,
    status: &impl Fn(String),
    wait_delay: impl FnMut(&AtomicBool, Duration) -> Result<(), String>,
    resolve: impl FnMut(bool) -> Result<R, String>,
    run_once: impl FnMut(
        R,
        bool,
        Option<&crate::stream::RecoveryPeer>,
        &Mutex<Option<Instant>>,
    ) -> Result<Reply, String>,
) -> Result<Reply, String> {
    run_stream_with_reconnect_with_clock(
        cancelled,
        offer_history,
        status,
        Instant::now,
        wait_delay,
        resolve,
        run_once,
    )
}

fn run_stream_with_reconnect_with_clock<R>(
    cancelled: &AtomicBool,
    offer_history: bool,
    status: &impl Fn(String),
    mut now: impl FnMut() -> Instant,
    mut wait_delay: impl FnMut(&AtomicBool, Duration) -> Result<(), String>,
    mut resolve: impl FnMut(bool) -> Result<R, String>,
    mut run_once: impl FnMut(
        R,
        bool,
        Option<&crate::stream::RecoveryPeer>,
        &Mutex<Option<Instant>>,
    ) -> Result<Reply, String>,
) -> Result<Reply, String> {
    let mut reconnect_to: Option<crate::stream::RecoveryPeer> = None;
    let mut attempt = 0usize;
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(Reply::Cancelled);
        }
        let delay = if attempt == 0 {
            None
        } else {
            match RECONNECT_DELAYS_SECS.get(attempt - 1).copied() {
                Some(delay) => Some(delay),
                None => break,
            }
        };
        let total = RECONNECT_DELAYS_SECS.len();
        if let Some(delay) = delay {
            status(format!("连接中断，{delay} 秒后重新连接（{attempt}/{total}）…"));
            if wait_delay(cancelled, Duration::from_secs(delay)).is_err() {
                return Ok(Reply::Cancelled);
            }
        }
        let route = match resolve(delay.is_some()) {
            Ok(endpoint) => endpoint,
            Err(_) if cancelled.load(Ordering::Acquire) => return Ok(Reply::Cancelled),
            Err(_) if delay.is_some() => {
                attempt += 1;
                continue;
            }
            Err(error) if offer_history => {
                return Ok(Reply::StreamRouteUnavailable(error));
            }
            Err(error) => return Err(error),
        };
        if delay.is_some() {
            status(format!("正在重新连接远端桌面（{attempt}/{total}）…"));
        }
        let connected_at = Mutex::new(None::<Instant>);
        let result = run_once(route, delay.is_some(), reconnect_to.as_ref(), &connected_at);
        match result {
            Ok(Reply::StreamInterrupted(peer)) => {
                reconnect_to = Some(peer);
                let connected_since = connected_at.lock().ok().and_then(|guard| *guard);
                if should_reset_reconnect_attempt(connected_since, now()) {
                    attempt = 1;
                } else {
                    attempt += 1;
                }
            }
            Ok(Reply::StreamRouteUnavailable(_)) if delay.is_some() => {
                attempt += 1;
            }
            Err(_) if cancelled.load(Ordering::Acquire) => return Ok(Reply::Cancelled),
            Err(_) if delay.is_some() => {
                attempt += 1;
            }
            result => return result,
        }
    }
    if cancelled.load(Ordering::Relaxed) {
        Ok(Reply::Cancelled)
    } else if offer_history {
        Ok(Reply::StreamRouteUnavailable(
            "自动重连已结束。请检查远端电脑和网络，或选择一条历史线路。".into(),
        ))
    } else {
        Err("自动重连已结束，请检查远端电脑和网络后重试。".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_profiles_retain_existing_fields_and_defaults() {
        let device: Device = serde_json::from_str(
            r#"{"id":"f2f1ef35-f9bf-4d2d-a1d5-0945b967c448","name":"客厅","address":"host.local","streamSettings":{"resolution":"1920x1200","framesPerSecond":90}}"#,
        )
        .unwrap();
        assert_eq!(device.target(), "f2f1ef35-f9bf-4d2d-a1d5-0945b967c448");
        let settings = device.stream_settings.unwrap();
        assert_eq!(settings.resolution, "1920x1200");
        assert!(settings.auto_bitrate);
    }

    #[test]
    fn auto_reconnect_retries_transient_errors_through_full_delay_budget() {
        let cancelled = AtomicBool::new(false);
        let mut delays = Vec::new();
        let mut step = 0usize;
        let result = run_stream_with_reconnect(
            &cancelled,
            false,
            &|_| {},
            |_, duration| {
                delays.push(duration.as_secs());
                Ok(())
            },
            |_| Ok(()),
            |(), is_reconnect, _, connected_at| {
                step += 1;
                match step {
                    1 => {
                        assert!(!is_reconnect);
                        *connected_at.lock().unwrap() = Some(Instant::now());
                        Ok(Reply::StreamInterrupted(
                            crate::stream::RecoveryPeer::for_window_test(),
                        ))
                    }
                    2 => {
                        assert!(is_reconnect);
                        Err("transient auth error on 48011".into())
                    }
                    3 => {
                        assert!(is_reconnect);
                        Err("transient 503 prepare failure".into())
                    }
                    4 => {
                        assert!(is_reconnect);
                        Err("transient wifi dhcp wait".into())
                    }
                    5 => {
                        assert!(is_reconnect);
                        Err("transient p2p re-punch".into())
                    }
                    6 => {
                        assert!(is_reconnect);
                        *connected_at.lock().unwrap() = Some(Instant::now());
                        Ok(Reply::StreamClosed)
                    }
                    _ => panic!("unexpected extra attempt"),
                }
            },
        );
        assert!(matches!(result, Ok(Reply::StreamClosed)));
        assert_eq!(delays, vec![2, 4, 8, 12, 16]);
    }

    #[test]
    fn auto_reconnect_resets_attempt_budget_after_healthy_reconnect() {
        let cancelled = AtomicBool::new(false);
        let mut delays = Vec::new();
        let mut step = 0usize;
        let clock = std::cell::Cell::new(Instant::now());
        let result = run_stream_with_reconnect_with_clock(
            &cancelled,
            false,
            &|_| {},
            || clock.get(),
            |_, duration| {
                delays.push(duration.as_secs());
                clock.set(clock.get() + duration);
                Ok(())
            },
            |_| Ok(()),
            |(), _, _, connected_at| {
                step += 1;
                match step {
                    // Initial stream connects stably (>= 15s), then drops.
                    1 => {
                        *connected_at.lock().unwrap() = Some(clock.get());
                        clock.set(clock.get() + MIN_STABLE_CONNECT_DURATION);
                        Ok(Reply::StreamInterrupted(
                            crate::stream::RecoveryPeer::for_window_test(),
                        ))
                    }
                    // Attempt 1 (2s) fails transiently; attempt 2 (4s) connects stably (>= 15s) and later drops.
                    2 => Err("transient launch failure".into()),
                    3 => {
                        *connected_at.lock().unwrap() = Some(clock.get());
                        clock.set(clock.get() + MIN_STABLE_CONNECT_DURATION);
                        Ok(Reply::StreamInterrupted(
                            crate::stream::RecoveryPeer::for_window_test(),
                        ))
                    }
                    // Budget must have reset back to [2, 4, 8, ...]: fail 2s & 4s, succeed on 8s.
                    4 => Err("transient failure after reset #1".into()),
                    5 => Err("transient failure after reset #2".into()),
                    6 => {
                        *connected_at.lock().unwrap() = Some(clock.get());
                        Ok(Reply::StreamClosed)
                    }
                    _ => panic!("unexpected extra attempt"),
                }
            },
        );
        assert!(matches!(result, Ok(Reply::StreamClosed)));
        assert_eq!(delays, vec![2, 4, 2, 4, 8]);
    }

    #[test]
    fn auto_reconnect_does_not_reset_budget_when_session_drops_before_stable_duration() {
        let cancelled = AtomicBool::new(false);
        let mut delays = Vec::new();
        let mut step = 0usize;
        let clock = std::cell::Cell::new(Instant::now());
        let result = run_stream_with_reconnect_with_clock(
            &cancelled,
            false,
            &|_| {},
            || clock.get(),
            |_, duration| {
                delays.push(duration.as_secs());
                clock.set(clock.get() + duration);
                Ok(())
            },
            |_| Ok(()),
            |(), _, _, connected_at| {
                step += 1;
                // Every attempt receives a first frame but drops after only 5s (< 15s stable threshold).
                *connected_at.lock().unwrap() = Some(clock.get());
                clock.set(clock.get() + Duration::from_secs(5));
                Ok(Reply::StreamInterrupted(
                    crate::stream::RecoveryPeer::for_window_test(),
                ))
            },
        );
        assert!(result.is_err());
        assert_eq!(step, 6);
        assert_eq!(delays, vec![2, 4, 8, 12, 16]);
    }

    #[test]
    fn display_json_serialization_is_backwards_compatible() {
        let legacy: Display =
            serde_json::from_str(r#"{"deviceId":"disp-1","name":"Main Monitor"}"#).unwrap();
        assert_eq!(legacy.device_id, "disp-1");
        assert_eq!(legacy.name, "Main Monitor");
        assert!(!legacy.is_primary);
        assert!(!legacy.is_virtual);
        assert!(legacy.modes.is_empty());
        assert!(legacy.scale_options.is_empty());
        assert_eq!(legacy.supports_window_gathering, None);
        assert_eq!(legacy.supports_display_scaling, None);

        let rich = Display {
            device_id: "vdd-0".into(),
            name: "Virtual".into(),
            is_primary: false,
            is_virtual: true,
            supports_exclusive_capture: Some(true),
            width: Some(2560),
            height: Some(1440),
            modes: vec![DisplayMode {
                width: 2560,
                height: 1440,
                fps: 120,
            }],
            scale_percent: Some(125),
            scale_options: vec![100, 125, 150],
            supports_window_gathering: Some(false),
            supports_display_scaling: Some(true),
        };
        let roundtrip: Display =
            serde_json::from_str(&serde_json::to_string(&rich).unwrap()).unwrap();
        assert_eq!(roundtrip, rich);
    }

    #[test]
    fn stream_settings_defaults_prefer_low_latency_and_auto_codec() {
        let defaults = StreamSettings::default();
        assert!(!defaults.enable_vsync);
        assert_eq!(defaults.video_codec, "auto");

        let partial: StreamSettings =
            serde_json::from_str(r#"{"resolution":"2560x1440","framesPerSecond":120}"#).unwrap();
        assert!(!partial.enable_vsync);
        assert_eq!(partial.video_codec, "auto");
        assert_eq!(partial.resolution, "2560x1440");
        assert_eq!(partial.frames_per_second, 120);
    }
}
