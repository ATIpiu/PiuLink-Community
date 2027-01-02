#[cfg(target_arch = "x86_64")]
use super::steam_package;
use super::{
    apply_format, device_format, display_context, find_fallback_physical, matched, preferred_bits,
    recovery_path, schedule_restoration, set_default, Devices, IPolicyConfig, POLICY_CLIENT, ROLES,
};
use anyhow::{ensure, Context, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::PathBuf, thread, time::Duration};
use windows::{
    core::HSTRING,
    Win32::{
        Media::Audio::DEVICE_STATE_ACTIVE,
        System::Com::{CoCreateInstance, CLSCTX_ALL},
    },
};
#[derive(Serialize, Deserialize)]
pub(super) struct Pending {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) generation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) driver_wait_until_ms: Option<u64>,
    pub(super) previous: [String; 3],
    pub(super) target: String,
    // Windows may change a second role when SetDefaultEndpoint succeeds.
    // Only an observed side effect is eligible for rollback on the next retry.
    #[serde(default, skip_serializing_if = "unlinked")]
    pub(super) linked: [Option<String>; 3],
    #[serde(default)]
    pub(super) format: Option<FormatChange>,
}

fn unlinked(roles: &[Option<String>; 3]) -> bool {
    roles.iter().all(Option::is_none)
}
#[derive(Serialize, Deserialize)]
pub(super) struct FormatChange {
    pub(super) original: Vec<u8>,
    pub(super) selected: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) before_apply: Option<Vec<u8>>,
}

impl FormatChange {
    pub(super) fn applied(original: Vec<u8>, selected: Vec<u8>) -> Option<Self> {
        (original != selected).then_some(Self { original, selected, before_apply: None })
    }

    pub(super) fn owns(&self, current: &[u8]) -> bool {
        current == self.selected || self.before_apply.as_deref() == Some(current)
    }
}

impl Pending {
    pub(super) fn can_use_independent_default(&self, current: &str) -> bool {
        self.driver_wait_until_ms.is_none() && !current.is_empty() && current != self.target
            && self.linked[0].as_deref() != Some(current)
    }

    pub(super) fn find_installed_driver_target(
        &mut self,
        endpoints: &[[String; 4]],
        now: u64,
    ) -> Result<bool> {
        if let Some(steam) = matched(endpoints, "Steam Streaming Speakers", true) {
            self.target = steam.to_owned();
            self.driver_wait_until_ms = None;
            Ok(true)
        } else {
            ensure!(
                self.driver_wait_until_ms.is_some_and(|deadline| now >= deadline),
                "waiting for the installed Steam render endpoint"
            );
            Ok(false)
        }
    }

    pub(super) fn remember_external_roles(&mut self, current: &[String; 3]) -> bool {
        let mut changed = false;
        for (previous, actual) in self.previous.iter_mut().zip(current) {
            if actual != &self.target && previous != actual {
                previous.clone_from(actual);
                changed = true;
            }
        }
        changed
    }
}

pub(super) fn wall_clock_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(target_arch = "x86_64")]
impl OutputLease {
    pub(super) fn try_install_speakers(&mut self, devices: &Devices) -> Result<()> {
        let directory = steam_package::vendor_directory()?;
        if !directory.join("SteamStreamingSpeakers.inf").try_exists()? {
            return Ok(());
        }
        if matched(&devices.endpoints()?, "Steam Streaming Speakers", true).is_some() {
            return Ok(());
        }
        let Some(package) = steam_package::Package::open(&directory)? else {
            return Ok(());
        };
        // A remote Windows session can hide the audio endpoint even when the
        // present PnP device is already bound to precisely this driver package.
        if package.already_bound(&directory)? {
            eprintln!("Audio: matching Steam speaker driver already bound");
            return Ok(());
        }
        let previous = display_context::read_defaults(devices)?.map(Option::unwrap_or_default);
        let mut intent = Pending {
            generation: Some(uuid::Uuid::new_v4().to_string()),
            driver_wait_until_ms: Some(wall_clock_ms() + 5000),
            previous,
            target: String::new(),
            linked: Default::default(),
            format: None,
        };
        self.record(&intent)?;
        let result = package.install();
        if let Ok(reboot) = &result {
            eprintln!("Audio: Windows accepted the Steam speaker driver (reboot requested: {reboot})");
            // Endpoint publication and automatic role changes can arrive
            // separately after SetupAPI returns. Give both the reference window.
            intent.driver_wait_until_ms = Some(wall_clock_ms() + 5000);
            self.write_pending(&intent, true)?;
            thread::sleep(Duration::from_secs(5));
        }
        // Once the synchronous call and its notification window finish,
        // retire a no-op install immediately, including access denied.
        intent.driver_wait_until_ms = Some(0);
        self.write_pending(&intent, true)?;
        self.restore()?;
        result.map(|_| ())
    }
}

pub struct OutputLease {
    _lock: fs::File,
    pub(super) path: PathBuf,
    pub(super) owned: bool,
    pub(super) managed_virtual: bool,
    pub(super) format_revision: u64,
    pub(super) target: Option<String>,
    pub(super) format_configured: bool,
}

impl OutputLease {
    pub(super) fn lock() -> Result<Self> {
        Self::lock_path(recovery_path()?)
    }

    pub(super) fn lock_path(path: PathBuf) -> Result<Self> {
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("route.lock"))?;
        lock.try_lock_exclusive()
            .context("audio output is owned by another Host")?;
        Ok(Self {
            _lock: lock,
            path,
            owned: false,
            managed_virtual: false,
            format_revision: 0,
            target: None,
            format_configured: false,
        })
    }

    pub(super) fn record(&mut self, pending: &Pending) -> Result<()> {
        self.write_pending(pending, self.owned)?;
        self.owned = true;
        if !pending.target.is_empty() {
            self.target = Some(pending.target.clone());
        }
        Ok(())
    }

    pub(super) fn write_pending(&self, pending: &Pending, replace: bool) -> Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
        serde_json::to_writer(&mut temp, pending)?;
        temp.flush()?;
        temp.as_file().sync_all()?;
        if replace {
            temp.persist(&self.path)?;
        } else {
            temp.persist_noclobber(&self.path)?;
        }
        Ok(())
    }

    pub(super) fn configure_virtual_format(
        &mut self,
        pending: &mut Pending,
        policy: &IPolicyConfig,
        channels: u8,
        bits: u16,
    ) -> Result<()> {
        let current = device_format(policy, &pending.target)?;
        let original = pending.format.as_ref()
            .filter(|change| change.owns(&current))
            .map_or_else(|| current.clone(), |change| change.original.clone());
        for candidate in crate::audio_format::virtual_candidates(channels, bits) {
            if current == candidate {
                pending.format = FormatChange::applied(original, current);
                self.format_configured = true;
                return Ok(());
            }
            // A crash before SetDeviceFormat finishes can leave either
            // the previous owned format or the proposed format installed.
            pending.format = Some(FormatChange {
                original: original.clone(),
                selected: candidate.clone(),
                before_apply: (current != original).then(|| current.clone()),
            });
            self.record(pending)?;
            let applied = apply_format(policy, &pending.target, &candidate);
            let readback = device_format(policy, &pending.target)?;
            if readback != current {
                self.format_revision = self.format_revision.wrapping_add(1);
                let exact = applied.is_ok() && readback == candidate;
                pending.format = FormatChange::applied(original, readback);
                self.record(pending)?;
                ensure!(exact, "virtual audio format differs from the negotiated format");
                self.format_configured = true;
                eprintln!("Audio: virtual stream output selected {bits} valid bits");
                return Ok(());
            }
        }
        pending.format = FormatChange::applied(original, current);
        if self.owned {
            self.record(pending)?;
        }
        anyhow::bail!("virtual output does not support the negotiated audio format");
    }

    pub(super) fn restore_stream_output(&mut self, channels: u8) -> Result<()> {
        if !self.managed_virtual {
            return Ok(());
        }
        let devices = Devices::open()?;
        let current = devices.roles()?;
        // Fast-path: if all 3 default roles already point at the virtual stream output,
        // avoid disk reads/writes and prevent self-induced OnDefaultDeviceChanged loops.
        if self
            .target
            .as_deref()
            .is_some_and(|target| all_roles_match(&current, target))
        {
            return Ok(());
        }
        let mut pending: Pending = serde_json::from_slice(&fs::read(&self.path)?)?;
        self.target = Some(pending.target.clone());
        if all_roles_match(&current, &pending.target) {
            return Ok(());
        }
        let previous_changed = pending.remember_external_roles(&current);
        let device = unsafe { devices.0.GetDevice(&HSTRING::from(&pending.target)) }?;
        ensure!(
            unsafe { device.GetState()? } == DEVICE_STATE_ACTIVE,
            "virtual stream output is unavailable"
        );
        // Keep later Windows selections recoverable if any role write fails
        // or the Host stops before the audio worker can release the lease.
        let policy = unsafe { CoCreateInstance(&POLICY_CLIENT, None, CLSCTX_ALL)? };
        if !self.format_configured && current[0] != pending.target {
            let bits = preferred_bits(&policy, &current[0]);
            self.configure_virtual_format(&mut pending, &policy, channels, bits)?;
        }
        // Only persist to disk (NamedTempFile + fsync) when the journaled state
        // actually changed, avoiding unnecessary blocking I/O on the 5ms audio thread.
        if previous_changed || !self.owned {
            self.record(&pending)?;
        }
        let mut first_error = None;
        for role in ROLES {
            let result = devices.role(role).and_then(|id| {
                if id == pending.target {
                    Ok(())
                } else {
                    set_default(&policy, &pending.target, role)
                }
            });
            if let Err(error) = result {
                first_error.get_or_insert(error);
            }
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        ensure!(
            devices.roles()?.iter().all(|id| id == &pending.target),
            "virtual stream output restoration incomplete"
        );
        eprintln!("Audio: reselected virtual stream output");
        Ok(())
    }

    pub(super) fn pending(&self) -> Result<Option<Pending>> {
        match fs::read(&self.path) {
            Ok(contents) => Ok(Some(serde_json::from_slice(&contents)?)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn restore(&mut self) -> Result<()> {
        self.restore_matching(None, false)
    }

    pub(super) fn restore_with_fallback(&mut self) -> Result<()> {
        self.restore_matching(None, true)
    }

    pub(super) fn restore_matching(
        &mut self,
        generation: Option<&str>,
        allow_unplugged_fallback: bool,
    ) -> Result<()> {
        let Some(mut pending) = self.pending()? else {
            return Ok(());
        };
        // A retry may wake after another stream has already recovered the old
        // endpoint and recorded its own route.
        if generation.is_some_and(|id| pending.generation.as_deref() != Some(id)) {
            return Ok(());
        }
        let devices = Devices::open()?;
        if pending.driver_wait_until_ms.is_some() {
            let inventory = devices.endpoints()?;
            if pending.find_installed_driver_target(&inventory, wall_clock_ms())? {
                self.write_pending(&pending, true)?;
            } else {
                fs::remove_file(&self.path)?;
                self.owned = false;
                self.target = None;
                self.format_configured = false;
                return Ok(());
            }
        }
        let policy = unsafe { CoCreateInstance(&POLICY_CLIENT, None, CLSCTX_ALL)? };
        let target_id = pending.target.clone();
        let fallback_physical = || {
            devices
                .endpoints()
                .ok()
                .and_then(|list| find_fallback_physical(&list, &target_id))
        };
        let roles = restore_roles(
            &mut pending,
            |i| devices.role(ROLES[i]),
            |i, id| set_default(&policy, id, ROLES[i]),
            |pending| self.write_pending(pending, true),
            |id| display_context::is_active(&devices, id),
            fallback_physical,
            allow_unplugged_fallback,
        );
        // The format is owned independently of the default roles. Restore it
        // even when a previous speaker for one role is still unavailable.
        if let Some(format) = pending.format {
            if display_context::is_active(&devices, &pending.target)? {
                let current = device_format(&policy, &pending.target)?;
                if format.owns(&current) && current != format.original {
                    apply_format(&policy, &pending.target, &format.original)?;
                    ensure!(
                        device_format(&policy, &pending.target)? == format.original,
                        "virtual output format restoration incomplete"
                    );
                }
            } else {
                eprintln!(
                    "Audio: skipping format restoration for unplugged target {}",
                    pending.target
                );
            }
        }
        roles?;
        fs::remove_file(&self.path)?;
        self.owned = false;
        self.target = None;
        self.format_configured = false;
        eprintln!("Audio: session output restored");
        Ok(())
    }
}

pub(super) fn all_roles_match(roles: &[String; 3], target: &str) -> bool {
    !target.is_empty() && roles.iter().all(|id| id == target)
}

pub(super) fn restore_roles(
    pending: &mut Pending,
    read: impl Fn(usize) -> Result<String>,
    set: impl Fn(usize, &str) -> Result<()>,
    save: impl Fn(&Pending) -> Result<()>,
    is_active: impl Fn(&str) -> Result<bool>,
    fallback_physical: impl Fn() -> Option<String>,
    allow_unplugged_fallback: bool,
) -> Result<()> {
    let mut error = None;
    for i in 0..3 {
        // A driver may have been installed when Windows had no default for this role.
        if pending.previous[i].is_empty() {
            continue;
        }
        let result = read(i).and_then(|current| {
            if current == pending.previous[i]
                || (current != pending.target && pending.linked[i].as_ref() != Some(&current))
            {
                return Ok(());
            }
            let id = pending.previous[i].clone();
            if !is_active(&id)? {
                if !allow_unplugged_fallback {
                    anyhow::bail!(
                        "previous audio output endpoint {id} for role {i} is currently unavailable"
                    );
                }
                if let Some(fallback) = fallback_physical() {
                    if set(i, &fallback).is_ok() {
                        pending.previous[i] = fallback;
                        save(pending)?;
                        return Ok(());
                    }
                }
                // Original endpoint is unplugged and no active physical fallback could be applied;
                // drop this role from the journal so route.json does not permanently poison future streams.
                pending.previous[i].clear();
                pending.linked[i] = None;
                save(pending)?;
                return Ok(());
            }
            let before: [_; 3] = std::array::from_fn(|j| read(j).ok());
            set(i, &id)?;
            let mut displaced = false;
            for (j, prior) in before.iter().enumerate() {
                let Some(prior) = prior else { continue };
                if j != i && prior != &id && read(j).ok().as_ref() == Some(&id) {
                    // The role just switched to this write's endpoint. If it
                    // held an independent selection, capture that actual
                    // selection instead of restoring an older journal value.
                    if prior != &pending.target && pending.linked[j].as_ref() != Some(prior) {
                        pending.previous[j].clone_from(prior);
                    }
                    pending.linked[j] = Some(id.clone());
                    displaced = true;
                }
            }
            if displaced {
                save(pending)?;
            }
            Ok(())
        });
        if let Err(e) = result {
            error.get_or_insert(e);
        }
    }
    for i in 0..3 {
        if pending.previous[i].is_empty() {
            continue;
        }
        let result = read(i).and_then(|current| {
            ensure!(
                current == pending.previous[i]
                    || (current != pending.target && pending.linked[i].as_ref() != Some(&current)),
                "audio output role {i} restoration incomplete"
            );
            Ok(())
        });
        if let Err(e) = result {
            error.get_or_insert(e);
        }
    }
    error.map_or(Ok(()), Err)
}

impl Drop for OutputLease {
    fn drop(&mut self) {
        if self.owned {
            if let Err(e) = display_context::com(|| self.restore()) {
                eprintln!("Audio: output restoration pending: {e}");
                if let Ok(Some(Pending { generation: Some(id), .. })) = self.pending() {
                    schedule_restoration(self.path.clone(), id);
                }
            }
        }
    }
}
