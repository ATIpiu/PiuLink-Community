use super::state::{ready, Entry, Invitation, InvitationRoute, Permit, Stage, State};
use super::storage::{
    device_name, fingerprint, is_token, load_saved_password, random_token, save_saved_password,
    verified_key, Device, Password, Settings,
};
use super::types::{
    Approval, Challenge, Channel, ChannelRoute, Decision, Enrollment, Outcome, TrustedDevice,
    ATTEMPTS_PER_WINDOW, CHALLENGE_LIFETIME, INVITATION_LIFETIME, MAX_CONCURRENT_PASSWORDS,
    MAX_PENDING, PERMIT_LIFETIME,
};
use super::wire::{Proof, Reply};
use anyhow::{ensure, Context, Result};
use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Instant,
};
use subtle::ConstantTimeEq;
use uuid::Uuid;
use zeroize::Zeroizing;

const TEMP_PASSWORD_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
const TEMP_PASSWORD_LEN: usize = 6;

fn generate_temp_password() -> Zeroizing<String> {
    let mut out = String::with_capacity(TEMP_PASSWORD_LEN);
    let alphabet_len = TEMP_PASSWORD_ALPHABET.len(); // 31
    let limit = (256 / alphabet_len) * alphabet_len; // 248, unbiased rejection bound
    let mut buf = [0u8; 16];
    while out.len() < TEMP_PASSWORD_LEN {
        OsRng.fill_bytes(&mut buf);
        for b in buf {
            if (b as usize) < limit {
                out.push(TEMP_PASSWORD_ALPHABET[(b as usize) % alphabet_len] as char);
                if out.len() == TEMP_PASSWORD_LEN {
                    break;
                }
            }
        }
    }
    Zeroizing::new(out)
}

fn temp_password_matches(expected: &str, candidate: &str) -> bool {
    if expected.is_empty() {
        return false;
    }
    let exp_norm = Zeroizing::new(expected.trim().to_ascii_lowercase());
    let cand_norm = Zeroizing::new(candidate.trim().to_ascii_lowercase());
    !exp_norm.is_empty()
        && cand_norm.len() == exp_norm.len()
        && bool::from(cand_norm.as_bytes().ct_eq(exp_norm.as_bytes()))
}

pub(crate) struct Authority {
    path: PathBuf,
    secret_path: PathBuf,
    host_pin: String,
    pub(super) state: Mutex<State>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TempPasswordRotationMode {
    #[default]
    AfterUse,
    Every5Min,
    Every10Min,
    CustomMinutes,
    Never,
}

impl TempPasswordRotationMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AfterUse => "afterUse",
            Self::Every5Min => "every5Min",
            Self::Every10Min => "every10Min",
            Self::CustomMinutes => "customMinutes",
            Self::Never => "never",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "afteruse" | "after_use" | "once" | "onetime" => Some(Self::AfterUse),
            "every5min" | "every_5_min" | "5m" | "5min" => Some(Self::Every5Min),
            "every10min" | "every_10_min" | "10m" | "10min" => Some(Self::Every10Min),
            "customminutes" | "custom_minutes" | "custom" => Some(Self::CustomMinutes),
            "never" | "manual" | "none" => Some(Self::Never),
            _ => None,
        }
    }

    pub fn interval_secs(self, custom_minutes: u32) -> Option<u64> {
        match self {
            Self::AfterUse | Self::Never => None,
            Self::Every5Min => Some(5 * 60),
            Self::Every10Min => Some(10 * 60),
            Self::CustomMinutes => Some(custom_minutes.clamp(1, 1440) as u64 * 60),
        }
    }
}

fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn maybe_rotate_expired_locked(state: &mut State) {
    let Some(interval_secs) = state
        .temp_password_rotation_mode
        .interval_secs(state.temp_password_rotation_minutes)
    else {
        return;
    };
    let now = now_epoch_secs();
    let last = state.temp_password_updated_at_epoch_secs;
    if last == 0 {
        state.temp_password_updated_at_epoch_secs = now;
        return;
    }
    if now >= last.saturating_add(interval_secs) {
        let mut next = generate_temp_password();
        while next.as_str().eq_ignore_ascii_case(state.temp_password.as_str()) {
            next = generate_temp_password();
        }
        state.temp_password = next;
        state.temp_password_updated_at_epoch_secs = now;
    }
}

impl Authority {
    pub fn open(profile: &Path, host_spki: &[u8]) -> Result<Self> {
        ensure!(!host_spki.is_empty(), "missing Host public key");
        let host_pin = fingerprint(host_spki);
        let path = profile.join("device-access.json");
        let secret_path = profile.join("device-access.secret");
        let settings = Settings::load(&path, &host_pin)?;
        let pending = secret_path.with_extension("secret.next");
        let current_password = load_saved_password(&secret_path, &host_pin, settings.password.as_ref())
            .or_else(|| load_saved_password(&pending, &host_pin, settings.password.as_ref()));
        Ok(Self {
            path,
            secret_path,
            host_pin,
            state: Mutex::new(State {
                settings,
                current_password,
                temp_password: generate_temp_password(),
                temp_password_rotation_mode: TempPasswordRotationMode::AfterUse,
                temp_password_rotation_minutes: 30,
                temp_password_updated_at_epoch_secs: now_epoch_secs(),
                entries: HashMap::new(),
                permits: HashMap::new(),
                once_devices: HashMap::new(),
                failed_passwords: VecDeque::new(),
                failed_local_passwords: VecDeque::new(),
                verifying_passwords: 0,
                invitation: None,
            }),
        })
    }

    fn state_lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn host_pin(&self) -> &str {
        &self.host_pin
    }

    pub fn enabled(&self) -> bool {
        true
    }

    pub fn is_once_owner(&self, owner: &[u8; 32]) -> bool {
        self.state_lock().once_devices.contains_key(owner)
    }

    pub fn device_trust_for_cert(&self, owner: &[u8; 32]) -> Option<bool> {
        let state = self.state_lock();
        if state.once_devices.contains_key(owner) {
            return Some(false);
        }
        state
            .settings
            .devices
            .iter()
            .find(|device| &device.certificate == owner)
            .map(|device| device.trusted)
    }

    pub fn has_password(&self) -> bool {
        self.state_lock().settings.password.is_some()
    }

    pub fn current_password(&self) -> Option<Zeroizing<String>> {
        self.state_lock().current_password.clone()
    }

    pub fn temp_password(&self) -> Zeroizing<String> {
        let mut state = self.state_lock();
        maybe_rotate_expired_locked(&mut state);
        state.temp_password.clone()
    }

    pub fn temp_password_rotation_mode(&self) -> TempPasswordRotationMode {
        self.state_lock().temp_password_rotation_mode
    }

    pub fn temp_password_rotation_minutes(&self) -> u32 {
        self.state_lock().temp_password_rotation_minutes.clamp(1, 1440)
    }

    pub fn set_temp_password_rotation(
        &self,
        mode: TempPasswordRotationMode,
        custom_minutes: Option<u32>,
    ) -> Result<()> {
        let mut state = self.state_lock();
        if let Some(mins) = custom_minutes {
            ensure!(
                (1..=1440).contains(&mins),
                "临时密码定时切换间隔需在 1 到 1440 分钟之间。"
            );
            state.temp_password_rotation_minutes = mins;
        }
        state.temp_password_rotation_mode = mode;
        if mode
            .interval_secs(state.temp_password_rotation_minutes)
            .is_some()
        {
            state.temp_password_updated_at_epoch_secs = now_epoch_secs();
        }
        Ok(())
    }

    pub fn rotate_temp_password(&self) -> Zeroizing<String> {
        let mut state = self.state_lock();
        let mut next = generate_temp_password();
        while next.as_str().eq_ignore_ascii_case(state.temp_password.as_str()) {
            next = generate_temp_password();
        }
        state.temp_password = next.clone();
        state.temp_password_updated_at_epoch_secs = now_epoch_secs();
        next
    }

    pub fn set_temp_password(&self, custom: &str) -> Result<Zeroizing<String>> {
        let trimmed = custom.trim();
        ensure!(
            (4..=32).contains(&trimmed.len()),
            "临时密码长度需在 4 到 32 个字符之间。"
        );
        ensure!(
            !trimmed.chars().any(|c| c.is_control()),
            "临时密码不能包含控制字符。"
        );
        let next = Zeroizing::new(trimmed.to_string());
        let mut state = self.state_lock();
        state.temp_password = next.clone();
        state.temp_password_updated_at_epoch_secs = now_epoch_secs();
        Ok(next)
    }

    pub fn has_active_grant(&self, owner: [u8; 32], local: crate::listener::HostAddress, remote: crate::listener::HostAddress) -> bool {
        let mut state = self.state_lock();
        let now = Instant::now();
        state.purge(now);
        state.permits.values().any(|permit| {
            permit.channel.owner == owner
                && state.route_enabled(permit.channel, now)
                && match permit.channel.route {
                    ChannelRoute::Lan => {
                        crate::enrollment_transport::local_route(local, remote)
                            && permit.channel.local == local
                            && permit.channel.remote == remote
                    }
                    ChannelRoute::Tunnel => local.ip().is_loopback() && remote.ip().is_loopback(),
                    ChannelRoute::Unavailable => false,
                }
        })
    }

    pub fn verify_local_password(&self, candidate: &str) -> std::result::Result<(), &'static str> {
        let (verifier, now) = {
            let mut state = self.state_lock();
            let now = Instant::now();
            state.purge(now);
            let Some(verifier) = state.settings.password.clone() else {
                return Ok(());
            };
            if state.failed_local_passwords.len() >= ATTEMPTS_PER_WINDOW {
                return Err("密码尝试次数过多，请一分钟后重试。");
            }
            (verifier, now)
        };
        if verifier.matches(candidate) {
            let mut state = self.state_lock();
            state.failed_local_passwords.clear();
            return Ok(());
        }
        let mut state = self.state_lock();
        state.purge(now);
        state.failed_local_passwords.push_back(now);
        Err("连接密码不正确，请重试。")
    }

    pub fn configure(&self, enabled: bool, password: Option<&str>) -> Result<()> {
        ensure!(enabled, "device access is always enabled");
        let derived = password.map(Password::derive).transpose()?;
        let mut state = self.state_lock();
        if state.settings.enabled && derived.is_none() && self.path.exists() {
            return Ok(());
        }
        let mut settings = state.settings.clone();
        settings.enabled = true;
        if let Some(derived) = derived {
            settings.password = Some(derived);
        }
        let pending = self.secret_path.with_extension("secret.next");
        if let Some(raw) = password {
            // Finish a previously committed rotation before reusing its staging slot.
            if load_saved_password(&pending, &self.host_pin, state.settings.password.as_ref()).is_some() {
                fs::rename(&pending, &self.secret_path)?;
            }
            save_saved_password(&pending, &self.host_pin, raw)?;
        }
        if let Err(error) = self.save_settings(&settings) {
            if password.is_some() { let _ = fs::remove_file(&pending); }
            return Err(error);
        }
        if let Some(raw) = password {
            // The verifier is the commit point. Startup also reads the staged file if
            // a crash or filesystem error precedes this final rename.
            if let Err(error) = fs::rename(&pending, &self.secret_path) {
                eprintln!("Warning: could not finalize rotated secret file: {error}");
                let _ = fs::remove_file(&self.secret_path);
                let _ = fs::rename(&pending, &self.secret_path);
            }
            state.current_password = Some(Zeroizing::new(raw.to_owned()));
        }
        state.settings = settings;
        state.clear_pending();
        state.failed_passwords.clear();
        state.failed_local_passwords.clear();
        state.close_invitation();
        Ok(())
    }

    /// Replace the active invitation. Only its SHA-256 digest is kept in memory.
    pub fn mint_invitation(&self, local: IpAddr) -> Result<Zeroizing<[u8; 32]>> {
        ensure!(
            matches!(local, IpAddr::V4(address) if !address.is_unspecified() && !address.is_multicast() && !address.is_broadcast()),
            "the invitation requires an explicit IPv4 address"
        );
        self.mint_for(InvitationRoute::Direct(local))
    }

    pub fn mint_tunnel_invitation(&self) -> Result<Zeroizing<[u8; 32]>> {
        self.mint_for(InvitationRoute::Tunnel)
    }

    fn mint_for(&self, route: InvitationRoute) -> Result<Zeroizing<[u8; 32]>> {
        let mut state = self.state_lock();
        ensure!(state.settings.enabled, "device access is disabled");
        let mut secret = Zeroizing::new([0; 32]);
        OsRng.fill_bytes(&mut *secret);
        state.close_invitation();
        state.invitation = Some(Invitation {
            digest: Sha256::digest(&*secret).into(),
            route,
            expires: Instant::now() + INVITATION_LIFETIME,
        });
        Ok(secret)
    }

    pub fn close_invitation(&self) {
        self.state_lock().close_invitation();
    }

    pub fn tunnel_active(&self) -> bool {
        self.state_lock().tunnel_active(Instant::now())
    }

    pub fn renew_tunnel_invitation(&self) -> bool {
        let mut state = self.state_lock();
        let now = Instant::now();
        if !state.tunnel_active(now) {
            return false;
        }
        if let Some(ref mut inv) = state.invitation {
            inv.expires = now + INVITATION_LIFETIME;
            true
        } else {
            false
        }
    }

    pub fn route_enabled(&self, channel: Channel) -> bool {
        self.state_lock().route_enabled(channel, Instant::now())
    }

    pub fn invitation_active(&self) -> bool {
        let state = self.state_lock();
        state.settings.enabled
            && state
                .invitation
                .as_ref()
                .is_some_and(|invite| invite.expires > Instant::now())
    }

    #[cfg(test)]
    pub(super) fn clear_pending(&self) {
        self.state_lock().clear_pending();
    }

    pub fn trusted_devices(&self) -> Vec<TrustedDevice> {
        let state = self.state_lock();
        let mut devices: Vec<_> = state
            .settings
            .devices
            .iter()
            .filter(|device| device.trusted)
            .map(|device| TrustedDevice {
                fingerprint: device.key.clone(),
                cert_fingerprint: hex::encode_upper(device.certificate),
                name: device.name.clone(),
            })
            .collect();
        devices.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then_with(|| left.fingerprint.cmp(&right.fingerprint))
        });
        devices
    }

    /// Grants permanent passwordless trust to an already-enrolled device.
    /// Requires a host connection password to be configured.
    pub fn grant_trust(&self, fingerprint: &str) -> Result<()> {
        let normalized = fingerprint.trim().to_ascii_uppercase();
        ensure!(is_token(&normalized), "Invalid device fingerprint");
        let mut state = self.state_lock();
        ensure!(
            state.settings.password.is_some(),
            "未设置连接密码时无法永久信任设备。"
        );
        let mut next = state.settings.clone();
        if let Some(device) = next.devices.iter_mut().find(|device| {
            device.key == normalized || hex::encode_upper(device.certificate) == normalized
        }) {
            if !device.trusted {
                device.trusted = true;
                self.save_settings(&next)?;
                state.settings = next;
            }
            return Ok(());
        }
        let once_owner = state
            .once_devices
            .iter()
            .find(|(_, device)| {
                device.key == normalized || hex::encode_upper(device.certificate) == normalized
            })
            .map(|(owner, _)| *owner)
            .context("Device is not registered")?;
        let mut promoted = state
            .once_devices
            .get(&once_owner)
            .context("Device is not registered")?
            .clone();
        promoted.trusted = true;
        let p_name = promoted.name.trim().to_owned();
        if !p_name.is_empty()
            && !p_name.eq_ignore_ascii_case("remote device")
            && !p_name.eq_ignore_ascii_case("piulink")
            && !p_name.eq_ignore_ascii_case("unknown")
            && p_name != "已配对设备"
            && p_name != "未知设备"
        {
            next.devices
                .retain(|d| !d.name.trim().eq_ignore_ascii_case(&p_name));
        }
        next.devices.push(promoted);
        self.save_settings(&next)?;
        state.once_devices.remove(&once_owner);
        state.settings = next;
        Ok(())
    }

    /// Grants permanent passwordless trust to an already-paired client by its
    /// TLS certificate SHA-256, enrolling a device-access record if none exists yet.
    pub fn grant_trust_for_paired(&self, certificate: [u8; 32], name: &str) -> Result<()> {
        let mut state = self.state_lock();
        ensure!(
            state.settings.password.is_some(),
            "未设置连接密码时无法永久信任设备。"
        );
        state.once_devices.remove(&certificate);
        let fp = hex::encode_upper(certificate);
        let mut next = state.settings.clone();
        if let Some(device) = next
            .devices
            .iter_mut()
            .find(|d| d.certificate == certificate || d.key.eq_ignore_ascii_case(&fp))
        {
            if !device.trusted {
                device.trusted = true;
                self.save_settings(&next)?;
                state.settings = next;
            }
            return Ok(());
        }
        let resolved_name = if name.trim().is_empty() {
            "已配对设备".to_owned()
        } else {
            name.trim().to_owned()
        };
        if !resolved_name.eq_ignore_ascii_case("remote device")
            && !resolved_name.eq_ignore_ascii_case("piulink")
            && !resolved_name.eq_ignore_ascii_case("unknown")
            && resolved_name != "已配对设备"
            && resolved_name != "未知设备"
        {
            next.devices
                .retain(|d| !d.name.trim().eq_ignore_ascii_case(&resolved_name));
        }
        next.devices.push(Device {
            key: fp,
            certificate,
            name: resolved_name,
            trusted: true,
        });
        self.save_settings(&next)?;
        state.settings = next;
        Ok(())
    }

    /// Revokes future passwordless grants without changing the stream certificate binding.
    pub fn revoke_trust(&self, fingerprint: &str) -> Result<[u8; 32]> {
        let normalized = fingerprint.trim().to_ascii_uppercase();
        ensure!(is_token(&normalized), "Invalid trusted device fingerprint");
        let mut state = self.state_lock();
        let mut next = state.settings.clone();
        let device = next
            .devices
            .iter_mut()
            .find(|device| {
                device.key.eq_ignore_ascii_case(&normalized)
                    || hex::encode_upper(device.certificate) == normalized
            })
            .context("Device trust is no longer active")?;
        let owner = device.certificate;
        if device.trusted {
            device.trusted = false;
            self.save_settings(&next)?;
            state.settings = next;
        }
        state.clear_owner_grants(owner);
        Ok(owner)
    }

    pub fn revoke(&self, owner: [u8; 32]) -> Result<()> {
        let mut state = self.state_lock();
        if state
            .settings
            .devices
            .iter()
            .any(|device| device.certificate == owner)
        {
            let mut settings = state.settings.clone();
            settings
                .devices
                .retain(|device| device.certificate != owner);
            self.save_settings(&settings)?;
            state.settings = settings;
        }
        state.clear_owner_grants(owner);
        Ok(())
    }

    pub fn revoke_all(&self) -> Result<()> {
        let mut state = self.state_lock();
        state.clear_pending();
        state.close_invitation();
        state.once_devices.clear();
        if !state.settings.devices.is_empty() {
            let mut settings = state.settings.clone();
            settings.devices.clear();
            self.save_settings(&settings)?;
            state.settings = settings;
        }
        Ok(())
    }

    pub fn approval_pending(&self, approval: &Approval) -> bool {
        self.approval_id_pending(approval.id)
    }

    pub fn approval_id_pending(&self, id: Uuid) -> bool {
        let mut state = self.state_lock();
        state.purge(Instant::now());
        state
            .entries
            .get(&id)
            .is_some_and(|entry| matches!(entry.stage, Stage::Approval(_)))
    }

    pub fn begin(&self, channel: Channel, allow_approval: bool) -> Option<Challenge> {
        let mut state = self.state_lock();
        let now = Instant::now();
        state.purge(now);
        let allow_approval = allow_approval
            && matches!(channel.route, ChannelRoute::Lan | ChannelRoute::Tunnel);
        if !state.settings.enabled
            || !state.route_enabled(channel, now)
            || state.entries.len() >= MAX_PENDING
            || (channel.route == ChannelRoute::Lan
                && !allow_approval
                && state.settings.password.is_none())
        {
            return None;
        }
        let id = Uuid::new_v4();
        let nonce = random_token();
        state.entries.insert(
            id,
            Entry {
                channel,
                nonce: nonce.clone(),
                expires: now + CHALLENGE_LIFETIME,
                allow_approval,
                invitation: None,
                stage: Stage::Challenge,
            },
        );
        Some(Challenge { id, nonce })
    }

    pub fn end(&self, id: Uuid) {
        self.state_lock().entries.remove(&id);
    }

    pub fn evaluate(&self, challenge: &Challenge, proof: Proof) -> Result<Outcome> {
        let mut state = self.state_lock();
        state.purge(Instant::now());
        if !state.settings.enabled {
            return Ok(Outcome::reject("Unavailable"));
        }
        let Some(entry) = state.entries.get(&challenge.id) else {
            return Ok(Outcome::reject("ProofRejected"));
        };
        if !matches!(entry.stage, Stage::Challenge) || entry.nonce != challenge.nonce {
            return Ok(Outcome::reject("ProofRejected"));
        }
        let Some(mut entry) = state.entries.remove(&challenge.id) else {
            return Ok(Outcome::reject("ProofRejected"));
        };
        let Some(key) = verified_key(&proof, &self.host_pin, &entry.nonce, &entry.channel.owner)
        else {
            return Ok(Outcome::reject("ProofRejected"));
        };
        let by_key = state.settings.devices.iter().find(|item| item.key == key);
        let by_cert = state
            .settings
            .devices
            .iter()
            .find(|item| item.certificate == entry.channel.owner);
        let placeholder_cert_key = by_cert.is_some_and(|item| {
            item.key
                .eq_ignore_ascii_case(&hex::encode_upper(item.certificate))
        });
        let key_cert_mismatch = by_key.is_some_and(|item| item.certificate != entry.channel.owner);
        let cert_taken_by_other_key =
            by_cert.is_some_and(|item| item.key != key && !placeholder_cert_key);
        let is_new = by_key.is_none() && by_cert.is_none();
        let device = Device {
            key,
            certificate: entry.channel.owner,
            name: by_key
                .or(by_cert)
                .map(|item| item.name.clone())
                .unwrap_or_else(|| device_name(proof.name.as_deref())),
            trusted: by_key
                .is_some_and(|item| !key_cert_mismatch && !cert_taken_by_other_key && item.trusted)
                || (by_key.is_none()
                    && !key_cert_mismatch
                    && placeholder_cert_key
                    && by_cert.is_some_and(|item| item.trusted)),
        };
        let allow_rebind = (placeholder_cert_key && !key_cert_mismatch)
            || (key_cert_mismatch
                && !cert_taken_by_other_key
                && (proof.password.is_some() || (proof.request_approval && entry.allow_approval)))
            || (cert_taken_by_other_key && proof.request_approval && entry.allow_approval);
        let allow_concurrent_password = proof.password.is_some();
        if let Some(status) =
            state.binding_status(&device, allow_rebind, allow_concurrent_password)
        {
            return Ok(Outcome::reject(status));
        }
        if (is_new || (!device.trusted && proof.invitation.is_some()))
            && (entry.channel.route != ChannelRoute::Lan
                || !proof.direct_address
                || proof.invitation.is_some())
        {
            let Some(digest) =
                state.verify_invitation(proof.invitation.as_deref(), entry.channel, Instant::now())
            else {
                return Ok(Outcome::reject("InviteRequired"));
            };
            entry.invitation = Some(digest);
        }
        if device.trusted {
            return Ok(ready(&mut state, challenge.id, entry, device, "trusted"));
        }
        if proof.request_approval
            && proof.password.is_none()
            && (entry.allow_approval || entry.invitation.is_some())
        {
            let approval = Approval {
                id: challenge.id,
                name: device.name.clone(),
                fingerprint: device.key.clone(),
                can_trust: false,
            };
            entry.stage = Stage::Approval(device);
            state.entries.insert(challenge.id, entry);
            return Ok(Outcome::Approval(approval));
        }

        let Some(password) = proof.password.as_deref() else {
            return Ok(Outcome::reject("PasswordRequired"));
        };
        let verifier = state.settings.password.clone();
        maybe_rotate_expired_locked(&mut state);
        let temp_password = state.temp_password.clone();
        if verifier.is_none() && temp_password.is_empty() {
            return Ok(Outcome::reject("PasswordRequired"));
        }
        if state.failed_passwords.len() + state.verifying_passwords >= ATTEMPTS_PER_WINDOW
            || state.verifying_passwords >= MAX_CONCURRENT_PASSWORDS
        {
            return Ok(Outcome::reject("RateLimited"));
        }
        entry.stage = Stage::VerifyPassword;
        state.entries.insert(challenge.id, entry);
        state.verifying_passwords += 1;
        drop(state);

        let perm_matched = verifier.as_ref().is_some_and(|v| v.matches(password));
        let temp_matched = !perm_matched && temp_password_matches(&temp_password, password);
        let verified = perm_matched || temp_matched;
        let now = Instant::now();
        let mut state = self.state_lock();
        state.verifying_passwords -= 1;
        state.purge(now);
        let Some(entry) = state.entries.remove(&challenge.id) else {
            return Ok(Outcome::reject("Unavailable"));
        };
        if !state.settings.enabled {
            return Ok(Outcome::reject("Unavailable"));
        }
        if !verified {
            state.failed_passwords.push_back(now);
            return Ok(Outcome::reject("PasswordRejected"));
        }
        if temp_matched && state.temp_password_rotation_mode == TempPasswordRotationMode::AfterUse {
            // Re-check under the lock so concurrent connections cannot reuse the same
            // one-time temporary password, then immediately rotate to expire it.
            if !temp_password_matches(&state.temp_password, password) {
                state.failed_passwords.push_back(now);
                return Ok(Outcome::reject("PasswordRejected"));
            }
            let mut next = generate_temp_password();
            while next.as_str().eq_ignore_ascii_case(state.temp_password.as_str()) {
                next = generate_temp_password();
            }
            state.temp_password = next;
            state.temp_password_updated_at_epoch_secs = now_epoch_secs();
        }
        // Cancel any pending approval for this device so the Host popup dismisses immediately
        // and ready() sees no conflicting pending entry.
        state.entries.retain(|_, pending_entry| {
            !matches!(
                &pending_entry.stage,
                Stage::Approval(pending)
                    if pending.key == device.key || pending.certificate == device.certificate
            )
        });
        Ok(ready(&mut state, challenge.id, entry, device, "password"))
    }

    pub fn decide(&self, approval: Approval, decision: Decision) -> Result<Outcome> {
        let mut state = self.state_lock();
        state.purge(Instant::now());
        let Some(entry) = state.entries.get(&approval.id) else {
            return Ok(Outcome::reject("ApprovalInterrupted"));
        };
        let Stage::Approval(device) = &entry.stage else {
            return Ok(Outcome::reject("ApprovalInterrupted"));
        };
        let mut device = device.clone();
        let Some(entry) = state.entries.remove(&approval.id) else {
            return Ok(Outcome::reject("ApprovalInterrupted"));
        };
        let method = match decision {
            Decision::Once => "once",
            Decision::Trust => {
                if !approval.can_trust || state.settings.password.is_none() {
                    return Ok(Outcome::reject("Declined"));
                }
                device.trusted = true;
                "trusted"
            }
            Decision::Deny => return Ok(Outcome::reject("Declined")),
        };
        Ok(ready(&mut state, approval.id, entry, device, method))
    }

    pub fn enroll(
        &self,
        enrollment: Enrollment,
        register: impl FnOnce(&str) -> Result<()>,
    ) -> Result<Reply> {
        let id = enrollment.id;
        let (device, method) = {
            let mut state = self.state_lock();
            let now = Instant::now();
            state.purge(now);
            let Some(entry) = state.entries.get(&id) else {
                return Ok(Reply::new("Unavailable"));
            };
            let Stage::Enrollment(device, method) = &entry.stage else {
                return Ok(Reply::new("Unavailable"));
            };
            if !state.entry_invitation_valid(entry, now) {
                state.entries.remove(&id);
                return Ok(Reply::new("InviteRequired"));
            }
            let (device, method) = (device.clone(), *method);
            if let Some(entry_mut) = state.entries.get_mut(&id) {
                entry_mut.stage = Stage::Enrolling(device.clone());
            }
            (device, method)
        };
        if let Err(error) = register(&device.name) {
            self.end(id);
            return Err(error.context("register streaming certificate"));
        }

        let now = Instant::now();
        let mut state = self.state_lock();
        state.purge(now);
        let Some(entry) = state.entries.remove(&id) else {
            return Ok(Reply::new("Unavailable"));
        };
        if !state.settings.enabled
            || !matches!(entry.stage, Stage::Enrolling(_))
            || state.permits.len() >= MAX_PENDING
        {
            return Ok(Reply::new("Unavailable"));
        }
        if !state.entry_invitation_valid(&entry, now) {
            return Ok(Reply::new("InviteRequired"));
        }
        let is_once = method == "once" && !device.trusted;
        let replaced_owners: Vec<[u8; 32]> = state
            .settings
            .devices
            .iter()
            .filter(|item| item.key == device.key || item.certificate == device.certificate)
            .map(|item| item.certificate)
            .collect();
        if is_once {
            if !replaced_owners.is_empty() {
                let mut settings = state.settings.clone();
                settings
                    .devices
                    .retain(|item| item.key != device.key && item.certificate != device.certificate);
                self.save_settings(&settings)?;
                state.settings = settings;
            }
            state.once_devices.insert(device.certificate, device);
        } else {
            state.once_devices.remove(&device.certificate);
            let mut settings = state.settings.clone();
            settings
                .devices
                .retain(|item| item.key != device.key && item.certificate != device.certificate);
            settings.devices.push(device);
            self.save_settings(&settings)?;
            state.settings = settings;
        }
        for owner in replaced_owners {
            state
                .permits
                .retain(|_, permit| permit.channel.owner != owner);
        }
        let token = random_token();
        state.permits.insert(
            token.clone(),
            Permit {
                channel: entry.channel,
                expires: now + PERMIT_LIFETIME,
                request: None,
            },
        );
        Ok(Reply {
            status: "Authorized",
            launch_permit: Some(token),
            method: Some(method),
        })
    }

    pub fn reserve(&self, token: &str, channel: Channel, request: Uuid) -> bool {
        let mut state = self.state_lock();
        state.purge(Instant::now());
        if !state.settings.enabled
            || !state.route_enabled(channel, Instant::now())
            || request.is_nil()
            || !is_token(token)
        {
            return false;
        }
        let Some(permit) = state.permits.get_mut(token) else {
            return false;
        };
        if permit.channel != channel || permit.request.is_some_and(|id| id != request) {
            return false;
        }
        permit.request = Some(request);
        true
    }

    pub fn consume(&self, token: &str, channel: Channel, request: Uuid) -> bool {
        let mut state = self.state_lock();
        state.purge(Instant::now());
        if !state.settings.enabled
            || !state.route_enabled(channel, Instant::now())
            || !is_token(token)
            || !state
                .permits
                .get(token)
                .is_some_and(|permit| permit.channel == channel && permit.request == Some(request))
        {
            return false;
        }
        state.permits.remove(token);
        true
    }

    fn save_settings(&self, settings: &Settings) -> Result<()> {
        crate::identity::save(&self.path, &serde_json::to_value(settings)?)
            .context("save device access settings")
    }
}
