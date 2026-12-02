use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use zeroize::Zeroize;

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: Option<String>,
    pub name: String,
    pub address: String,
    pub stream_settings: Option<StreamSettings>,
    pub display_id: Option<String>,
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
    #[serde(flatten)]
    pub extras: crate::profile_settings::StreamExtras,
}

impl Default for StreamSettings {
    fn default() -> Self {
        Self {
            resolution: "1280x720".into(),
            frames_per_second: 60,
            bitrate_kbps: 20_000,
            auto_bitrate: true,
            auto_bitrate_preference: "balanced".into(),
            video_codec: "auto".into(),
            display_mode: "fullscreen".into(),
            audio_configuration: "stereo".into(),
            enable_hdr: false,
            desktop_mouse_mode: true,
            play_audio_on_host: false,
            enable_vsync: true,
            share_clipboard: true,
            extras: crate::profile_settings::StreamExtras::default(),
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Display {
    pub device_id: String,
    pub name: String,
}

pub enum Action {
    LoadDevices,
    Discover,
    Save(String, String),
    #[cfg(windows)]
    Edit(String, String, String),
    Configure(String, StreamSettings, Option<String>),
    Remove(String),
    Pair(String, String),
    Apps(String),
    Displays(String),
    Stream {
        target: String,
        app: String,
        display: Option<String>,
        settings: StreamSettings,
        privacy: bool,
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
    Paired,
    Apps(Vec<String>),
    Displays(Vec<Display>),
    StreamClosed,
    StreamInterrupted(crate::stream::RecoveryPeer),
    StreamReadyToReconfigure(crate::stream::RecoveryPeer),
    Woken,
    ClosedRemoteApp,
    Cancelled,
}

#[derive(Deserialize)]
pub struct Prompt {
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
        Self::call_with_status(action, cancelled, prompt, |_| {})
    }

    pub fn call_with_status(
        action: Action,
        cancelled: &AtomicBool,
        prompt: impl Fn(Prompt, mpsc::Sender<Answer>) + Send + Sync,
        status: impl Fn(String),
    ) -> Result<Reply, String> {
        use crate::{devices, invite, native_session};
        match &action {
            Action::LoadDevices
            | Action::Discover
            | Action::Configure(..)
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
            Action::Pair(target, pin) => {
                let (address, route) = Self::resolve(target, cancelled)?;
                let expected_key = route.as_ref().and_then(invite::Route::host_key);
                return match native_session::pair(&address, pin, expected_key, cancelled)? {
                    native_session::NativePair::Paired => Ok(Reply::Paired),
                    native_session::NativePair::Cancelled => Ok(Reply::Cancelled),
                };
            }
            Action::Apps(target) | Action::Displays(target) | Action::Quit(target) => {
                let (address, _route) = Self::resolve(target, cancelled)?;
                let result = match &action {
                    Action::Apps(_) => native_session::apps(&address, cancelled).map(Reply::Apps),
                    Action::Displays(_) => native_session::displays(&address).map(|displays| {
                        Reply::Displays(
                            displays
                                .into_iter()
                                .map(|display| Display {
                                    device_id: display.id,
                                    name: display.name,
                                })
                                .collect(),
                        )
                    }),
                    _ => native_session::quit(&address, cancelled).map(|()| Reply::ClosedRemoteApp),
                };
                return if cancelled.load(Ordering::Relaxed) {
                    Ok(Reply::Cancelled)
                } else {
                    result
                };
            }
            Action::Stream {
                target,
                app,
                display,
                settings,
                privacy,
                reconfigure_from,
                reconfigure,
            } => {
                let mut reconnect_to = None;
                for (attempt, delay) in [None, Some(2), Some(5), Some(10)].into_iter().enumerate() {
                    if cancelled.load(Ordering::Relaxed) {
                        return Ok(Reply::Cancelled);
                    }
                    if let Some(delay) = delay {
                        status(format!("连接中断，{delay} 秒后重新连接（{attempt}/3）…"));
                        if crate::stream::wait(cancelled, std::time::Duration::from_secs(delay))
                            .is_err()
                        {
                            return Ok(Reply::Cancelled);
                        }
                    }
                    let (address, route) = match Self::resolve(target, cancelled) {
                        Ok(endpoint) => endpoint,
                        Err(_) if delay.is_some() => continue,
                        Err(error) => return Err(error),
                    };
                    if delay.is_some() {
                        if native_session::stream_advertisement(&address).is_err() {
                            continue;
                        }
                        status(format!("正在重新连接远端桌面（{attempt}/3）…"));
                    }
                    let result = crate::stream::run(
                        crate::stream::StreamRequest {
                            address: &address,
                            app,
                            display: display.as_deref(),
                            settings,
                            privacy: *privacy,
                            label: None,
                            invite: route.as_ref().map(crate::stream::InviteAccess::from_route),
                            auto_reconnect: true,
                            reconnect_to: reconnect_to.as_ref().or(reconfigure_from.as_ref()),
                            reconfigure: Some(reconfigure),
                            reconfigure_app_id: reconfigure_from
                                .as_ref()
                                .filter(|_| delay.is_none())
                                .and_then(crate::stream::RecoveryPeer::app_id),
                        },
                        cancelled,
                        &prompt,
                    );
                    match result {
                        Ok(Reply::StreamInterrupted(peer)) => reconnect_to = Some(peer),
                        result => return result,
                    }
                }
                return if cancelled.load(Ordering::Relaxed) {
                    Ok(Reply::Cancelled)
                } else {
                    Err("自动重连已结束，请检查远端电脑和网络后重试。".into())
                };
            }
        }
    }

    fn resolve(
        target: &str,
        cancelled: &AtomicBool,
    ) -> Result<(String, Option<crate::invite::Route>), String> {
        crate::devices::resolve_metadata(crate::devices::target_metadata(target)?, cancelled)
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
}
