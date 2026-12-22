use super::{
    display_context, matched, preferred_bits, sanitize_previous_roles, set_default,
    virtual_endpoint, Devices, OutputLease, Pending, POLICY_CLIENT, ROLES,
};
use crate::engine_config::AudioSinks;
use anyhow::{ensure, Context, Result};
use std::sync::{Arc, Mutex};
use windows::Win32::{
    Media::Audio::eConsole,
    System::Com::{CoCreateInstance, CLSCTX_ALL},
};
pub struct Route {
    pub sinks: AudioSinks,
    pub local_playback: bool,
    pub continuous: bool,
    pub ownership: Arc<AudioRouteCoordinator>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RouteKey {
    physical: Option<String>,
    virtual_sink: Option<String>,
    local_playback: bool,
    channels: u8,
}

struct ActiveRoute<T> {
    key: RouteKey,
    users: usize,
    lease: T,
}

struct SharedRoute<T> {
    active: Mutex<Option<ActiveRoute<T>>>,
}

impl<T> Default for SharedRoute<T> {
    fn default() -> Self {
        Self {
            active: Mutex::new(None),
        }
    }
}

impl<T> SharedRoute<T> {
    #[cfg(test)]
    fn acquire(&self, key: RouteKey, create: impl FnOnce() -> Result<T>) -> Result<()> {
        self.acquire_with(key, create, |_| ())
    }

    fn acquire_with<R>(
        &self,
        key: RouteKey,
        create: impl FnOnce() -> Result<T>,
        inspect: impl FnOnce(&T) -> R,
    ) -> Result<R> {
        let mut active = self.active.lock().unwrap();
        if let Some(current) = active.as_mut() {
            ensure!(
                current.key == key,
                "audio output route conflicts with active stream"
            );
            current.users = current
                .users
                .checked_add(1)
                .context("audio route user count exhausted")?;
            return Ok(inspect(&current.lease));
        }
        let lease = create()?;
        let observed = inspect(&lease);
        *active = Some(ActiveRoute {
            key,
            users: 1,
            lease,
        });
        Ok(observed)
    }

    fn release(&self, key: &RouteKey) {
        let mut active = self.active.lock().unwrap();
        let Some(current) = active.as_mut() else {
            return;
        };
        if &current.key != key {
            return;
        }
        current.users -= 1;
        if current.users == 0 {
            // Keep the mutex held through OutputLease::drop and its journaled
            // endpoint restoration so a new route cannot race that rollback.
            drop(active.take());
        }
    }
}

#[derive(Default)]
pub struct AudioRouteCoordinator {
    state: SharedRoute<OutputLease>,
}

pub struct AudioRouteLease {
    ownership: Arc<AudioRouteCoordinator>,
    key: RouteKey,
    format_revision: u64,
}

impl AudioRouteLease {
    pub(crate) fn restore_stream_output(&mut self) -> Result<bool> {
        let mut active = self.ownership.state.active.lock().unwrap();
        let route = active.as_mut()
            .filter(|route| route.key == self.key)
            .context("audio route is no longer active")?;
        let result = route.lease.restore_stream_output(self.key.channels);
        let changed = self.format_revision != route.lease.format_revision;
        self.format_revision = route.lease.format_revision;
        result.map(|_| changed)
    }
}

impl Drop for AudioRouteLease {
    fn drop(&mut self) {
        self.ownership.state.release(&self.key);
    }
}

impl Route {
    pub(super) fn select<'a>(&self, devices: &'a [[String; 4]], default: &'a str) -> Result<(&'a str, bool)> {
        let physical = self.sinks.physical.as_deref();
        if !self.local_playback || (physical.is_none() && default.is_empty()) {
            if let Some(id) = virtual_endpoint(&self.sinks, devices) {
                return Ok((id, true));
            }
            if !self.local_playback {
                eprintln!("Audio: virtual speakers unavailable while local playback is disabled; falling back to default physical audio output.");
            }
        }
        let result = match physical {
            Some(name) => {
                matched(devices, name, false).context("configured audio sink is unavailable")
            }
            None => Ok(default),
        }?;
        ensure!(!result.is_empty(), "no audio render endpoint is available");
        Ok((result, false))
    }

    pub fn acquire(self, channels: u8) -> Result<AudioRouteLease> {
        let key = RouteKey {
            physical: self.sinks.physical.clone(),
            virtual_sink: self.sinks.virtual_sink.clone(),
            local_playback: self.local_playback,
            channels,
        };
        let ownership = self.ownership.clone();
        let format_revision = ownership.state.acquire_with(
            key.clone(),
            || display_context::com(|| self.acquire_output(channels)),
            |lease| lease.format_revision,
        )?;
        Ok(AudioRouteLease {
            ownership,
            key,
            format_revision,
        })
    }

    fn acquire_output(&self, channels: u8) -> Result<OutputLease> {
        self.acquire_locked(channels, OutputLease::lock()?)
    }

    pub(super) fn acquire_locked(&self, channels: u8, mut lease: OutputLease) -> Result<OutputLease> {
        let devices = Devices::open()?;
        if let Err(error) = lease.restore() {
            // A disconnected endpoint can retain a format/role journal until it
            // returns. Streaming the independent current default needs no write.
            if self.local_playback && self.sinks.physical.is_none() {
                if let (Some(pending), Ok(current)) = (lease.pending()?, devices.role(eConsole)) {
                    if pending.can_use_independent_default(&current) {
                        eprintln!("Audio: using current default while disconnected endpoint restoration is pending: {error}");
                        lease.owned = true;
                        return Ok(lease);
                    }
                }
            }
            // If the previous physical speaker/headset is still unplugged when a new
            // stream acquires audio routing, fall back to an active physical speaker
            // (or clear the stale role) rather than permanently silencing future streams.
            if let Err(fallback_error) = lease.restore_with_fallback() {
                return Err(fallback_error);
            }
        }
        #[cfg(target_arch = "x86_64")]
        if self.sinks.install_steam_drivers {
            if let Err(error) = lease.try_install_speakers(&devices) {
                eprintln!("Audio: optional Steam speaker installation: {error:#}");
                // A partial driver operation may have changed a role. Resolve
                // its journal before starting an independent route mutation.
                lease.restore()?;
            }
        }
        if self.local_playback && self.sinks.physical.is_none() && devices.role(eConsole).is_ok() {
            return Ok(lease);
        }
        let mut previous = devices.roles()?;
        let inventory = devices.endpoints()?;
        let (selected, virtual_device) = self.select(&inventory, &previous[0])?;
        let target = selected.to_owned();
        if target == previous[0] && !virtual_device {
            return Ok(lease);
        }
        if virtual_device {
            sanitize_previous_roles(&mut previous, &target, &inventory);
        }
        let policy = unsafe { CoCreateInstance(&POLICY_CLIENT, None, CLSCTX_ALL)? };
        let mut pending = Pending {
            generation: Some(uuid::Uuid::new_v4().to_string()),
            driver_wait_until_ms: None,
            target,
            previous,
            linked: Default::default(),
            format: None,
        };
        if virtual_device {
            let bits = preferred_bits(&policy, &pending.previous[0]);
            lease.configure_virtual_format(&mut pending, &policy, channels, bits)?;
        }
        lease.record(&pending)?;
        for role in ROLES {
            set_default(&policy, &pending.target, role)?;
        }
        ensure!(
            devices.roles()?.iter().all(|d| d == &pending.target),
            "audio output switch was not applied"
        );
        lease.managed_virtual = virtual_device;
        eprintln!("Audio: session output selected");
        Ok(lease)
    }
}

#[cfg(test)]
mod ownership_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone)]
    struct TestKey(u8);

    impl From<TestKey> for RouteKey {
        fn from(value: TestKey) -> Self {
            Self {
                physical: None,
                virtual_sink: Some(format!("test-{}", value.0)),
                local_playback: false,
                channels: value.0,
            }
        }
    }

    struct DropCount(Arc<AtomicUsize>);

    impl Drop for DropCount {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn compatible_users_share_one_lease_until_the_last_release() {
        let state = SharedRoute::default();
        let drops = Arc::new(AtomicUsize::new(0));
        let key = RouteKey::from(TestKey(6));
        state
            .acquire(key.clone(), || Ok(DropCount(drops.clone())))
            .unwrap();
        state
            .acquire(key.clone(), || panic!("compatible join reapplied route"))
            .unwrap();
        assert_eq!(state.active.lock().unwrap().as_ref().unwrap().users, 2);

        state.release(&key);
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        assert_eq!(state.active.lock().unwrap().as_ref().unwrap().users, 1);

        state.release(&key);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert!(state.active.lock().unwrap().is_none());
    }

    #[test]
    fn incompatible_route_is_rejected_without_releasing_incumbent() {
        let state = SharedRoute::default();
        let drops = Arc::new(AtomicUsize::new(0));
        let incumbent = RouteKey::from(TestKey(2));
        state
            .acquire(incumbent.clone(), || Ok(DropCount(drops.clone())))
            .unwrap();
        let attempted = state.acquire(RouteKey::from(TestKey(8)), || {
            panic!("conflicting route must not change endpoint state")
        });
        assert!(attempted.is_err());
        assert_eq!(state.active.lock().unwrap().as_ref().unwrap().users, 1);
        assert_eq!(drops.load(Ordering::SeqCst), 0);

        state.release(&incumbent);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn failed_initial_route_does_not_leave_an_owner() {
        let state = SharedRoute::<DropCount>::default();
        let key = RouteKey::from(TestKey(2));
        let result = state.acquire(key, || anyhow::bail!("simulated output switch failure"));
        assert!(result.is_err());
        assert!(state.active.lock().unwrap().is_none());
    }

    #[test]
    fn acquire_with_observes_initial_and_shared_format_revision() {
        let state = SharedRoute::<u64>::default();
        let key = RouteKey::from(TestKey(2));
        let initial = state
            .acquire_with(key.clone(), || Ok(3), |rev| *rev)
            .unwrap();
        assert_eq!(initial, 3);
        let shared = state
            .acquire_with(key.clone(), || panic!("must reuse active lease"), |rev| *rev)
            .unwrap();
        assert_eq!(shared, 3);
        state.release(&key);
        state.release(&key);
        assert!(state.active.lock().unwrap().is_none());
    }
}
