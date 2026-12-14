//! Invite link enable/rotate/disable and rendezvous registration payload builder.

use crate::host_state::{now_epoch_secs, HostStateStore};
use anyhow::{bail, Context, Result};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const OFFICIAL_INVITE_SERVICE: &str = "https://atipiu.org:8443/piulink/";
pub const INVITE_TTL_SECS: u64 = 90;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RendezvousRegistrationPayload {
    pub version: u32,
    pub host_fingerprint: String,
    pub owner_token: String,
    pub service_url: String,
    pub http_port: u16,
    #[serde(default)]
    pub custom_port: Option<u16>,
    pub ttl_secs: u64,
    pub generated_at_epoch_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteStatusReport {
    pub enabled: bool,
    pub allow_public_direct: bool,
    pub service_url: String,
    pub link: Option<String>,
    pub http_port: u16,
    #[serde(default)]
    pub custom_port: Option<u16>,
}

/// Normalizes an invite rendezvous service URL (`"official"` maps to `OFFICIAL_INVITE_SERVICE`),
/// aligned with `packages/rendezvous/HostInvite.cs:NormalizeService`.
pub fn normalize_service_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("official") {
        return Ok(OFFICIAL_INVITE_SERVICE.to_string());
    }
    if !trimmed.starts_with("https://") {
        bail!("Invite service URL must use https:// (or 'official').");
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("Invalid invite service URL: contains whitespace or control characters.");
    }
    if trimmed
        .chars()
        .any(|c| matches!(c, '?' | '#' | '&' | '\\' | '@'))
    {
        bail!("Invalid invite service URL: query/fragment/credential delimiters are not permitted.");
    }
    let rest = &trimmed["https://".len()..];
    let (authority, path_rest) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        bail!("Invalid invite service URL authority: {trimmed}");
    }
    let trimmed_path = path_rest.trim_end_matches('/');
    if !matches!(trimmed_path, "" | "/piulink") {
        bail!("Invalid invite service URL path (expected / or /piulink/): {trimmed}");
    }
    Ok(format!("https://{authority}/piulink/"))
}

pub fn generate_owner_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn encode_lower_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Formats an invite link compatible with `packages/rendezvous/HostInvite.cs`:
/// `<serviceBase>join#<sha256_lower_hex("{owner}\n{hostId}")>.<hostId_uuid_D>`.
pub fn format_invite_link(
    host_id: &str,
    owner_token: &str,
    service_url: &str,
) -> Result<String> {
    let parsed_id = Uuid::parse_str(host_id.trim())
        .with_context(|| format!("invalid UUID host ID for invite link: {host_id}"))?;
    let host_id_d = parsed_id.hyphenated().to_string();
    let service_base = normalize_service_url(service_url)?;
    let room_input = format!("{owner_token}\n{host_id_d}");
    let room = encode_lower_hex(&Sha256::digest(room_input.as_bytes()));
    Ok(format!("{service_base}join#{room}.{host_id_d}"))
}

pub struct InviteManager;

impl InviteManager {
    pub fn status(store: &HostStateStore) -> InviteStatusReport {
        let data = store.data();
        InviteStatusReport {
            enabled: data.allow_public_direct && data.invite.enabled && data.invite.owner_token.is_some(),
            allow_public_direct: data.allow_public_direct,
            service_url: data.invite.service_url.clone(),
            link: if data.allow_public_direct && data.invite.enabled {
                data.invite.last_link.clone()
            } else {
                None
            },
            http_port: data.configured_http_port(),
            custom_port: data.custom_port,
        }
    }

    pub fn set_service(store: &mut HostStateStore, service: &str) -> Result<String> {
        if store.data().invite.enabled {
            bail!("Stop the active invitation before changing its service.");
        }
        let normalized = normalize_service_url(service)?;
        store.data_mut().invite.service_url = normalized.clone();
        store.save()?;
        Ok(normalized)
    }

    pub fn enable(store: &mut HostStateStore) -> Result<(String, RendezvousRegistrationPayload)> {
        if !store.data().allow_public_direct {
            bail!("Public direct connections are disabled. Enable public-direct before creating an invitation.");
        }
        let owner_token = store
            .data()
            .invite
            .owner_token
            .clone()
            .unwrap_or_else(generate_owner_token);
        let service_url = normalize_service_url(&store.data().invite.service_url)?;
        let http_port = store.data().configured_http_port();
        let custom_port = store.data().custom_port;
        let fp = store.host_fingerprint().to_string();
        let host_id = store.host_id().to_string();
        let link = format_invite_link(&host_id, &owner_token, &service_url)?;

        let inv = &mut store.data_mut().invite;
        inv.enabled = true;
        inv.service_url = service_url.clone();
        inv.owner_token = Some(owner_token.clone());
        inv.last_link = Some(link.clone());
        store.save()?;

        let payload = RendezvousRegistrationPayload {
            version: 1,
            host_fingerprint: fp,
            owner_token,
            service_url,
            http_port,
            custom_port,
            ttl_secs: INVITE_TTL_SECS,
            generated_at_epoch_secs: now_epoch_secs(),
        };
        Ok((link, payload))
    }

    pub fn rotate(store: &mut HostStateStore) -> Result<(String, RendezvousRegistrationPayload)> {
        if !store.data().allow_public_direct {
            bail!("Public direct connections are disabled. Enable public-direct before rotating an invitation.");
        }
        store.data_mut().invite.owner_token = Some(generate_owner_token());
        Self::enable(store)
    }

    pub fn disable(store: &mut HostStateStore) -> Result<()> {
        let inv = &mut store.data_mut().invite;
        inv.enabled = false;
        inv.owner_token = None;
        inv.last_link = None;
        store.save()
    }

    pub fn build_registration_payload(store: &HostStateStore) -> Option<RendezvousRegistrationPayload> {
        let data = store.data();
        if !data.allow_public_direct || !data.invite.enabled {
            return None;
        }
        let owner_token = data.invite.owner_token.clone()?;
        Some(RendezvousRegistrationPayload {
            version: 1,
            host_fingerprint: data.host_fingerprint.clone(),
            owner_token,
            service_url: data.invite.service_url.clone(),
            http_port: data.configured_http_port(),
            custom_port: data.custom_port,
            ttl_secs: INVITE_TTL_SECS,
            generated_at_epoch_secs: now_epoch_secs(),
        })
    }
}

/// Outcome of a stop-aware startup retry loop.
#[derive(Debug)]
pub enum StartupRetryOutcome<T> {
    Ready(T),
    Stopped,
    Exhausted(anyhow::Error),
}

/// Runs `attempt` up to `max_attempts` times, sleeping up to `retry_delay` between failures while
/// polling `stop` so a shutdown signal immediately aborts startup retries.
pub fn run_startup_retry_loop<T, F>(
    stop: &AtomicBool,
    max_attempts: usize,
    retry_delay: Duration,
    mut attempt: F,
) -> StartupRetryOutcome<T>
where
    F: FnMut(usize) -> Result<T>,
{
    let attempts = max_attempts.max(1);
    let mut last_err = None;
    for idx in 0..attempts {
        if stop.load(Ordering::Acquire) {
            return StartupRetryOutcome::Stopped;
        }
        match attempt(idx) {
            Ok(val) => return StartupRetryOutcome::Ready(val),
            Err(err) => {
                last_err = Some(err);
                if idx + 1 >= attempts {
                    break;
                }
                let deadline = Instant::now() + retry_delay;
                while Instant::now() < deadline {
                    if stop.load(Ordering::Acquire) {
                        return StartupRetryOutcome::Stopped;
                    }
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    std::thread::sleep(remaining.min(Duration::from_millis(10)));
                }
            }
        }
    }
    StartupRetryOutcome::Exhausted(
        last_err.unwrap_or_else(|| anyhow::anyhow!("startup retry loop exhausted")),
    )
}

#[derive(Debug, Default)]
struct InviteRenewalState {
    stopped: bool,
    pending_renewal_scheduled: bool,
    initial_publish_completed: bool,
    renewal_count: usize,
}

/// Coordinates initial invite publication and periodic renewal while guaranteeing that a
/// concurrent shutdown (`stop()`) cancels any pending renewal — even when shutdown races with
/// the initial publish call.
#[derive(Clone)]
pub struct InviteRenewalController {
    stop: Arc<AtomicBool>,
    state: Arc<(Mutex<InviteRenewalState>, Condvar)>,
}

impl InviteRenewalController {
    pub fn new(stop: Arc<AtomicBool>) -> Self {
        Self {
            stop,
            state: Arc::new((Mutex::new(InviteRenewalState::default()), Condvar::new())),
        }
    }

    /// Signals shutdown and cancels any pending or future invite renewal.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let (lock, cv) = &*self.state;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        st.stopped = true;
        st.pending_renewal_scheduled = false;
        cv.notify_all();
    }

    pub fn is_stopped(&self) -> bool {
        if self.stop.load(Ordering::Acquire) {
            return true;
        }
        let (lock, _) = &*self.state;
        lock.lock().unwrap_or_else(|e| e.into_inner()).stopped
    }

    pub fn has_pending_renewal(&self) -> bool {
        let (lock, _) = &*self.state;
        lock.lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_renewal_scheduled
    }

    pub fn renewal_count(&self) -> usize {
        let (lock, _) = &*self.state;
        lock.lock().unwrap_or_else(|e| e.into_inner()).renewal_count
    }

    /// Runs an initial publish and then renews on `renew_interval` until `stop()` is called.
    /// If `stop()` is invoked before or during the initial publish, no renewal is scheduled.
    pub fn run_publish_and_renew<F>(
        &self,
        payload: &RendezvousRegistrationPayload,
        renew_interval: Duration,
        mut publish_fn: F,
    ) -> Result<()>
    where
        F: FnMut(&RendezvousRegistrationPayload) -> Result<()>,
    {
        if self.is_stopped() {
            return Ok(());
        }

        // Initial publish runs outside the mutex so `stop()` can race cleanly without blocking.
        publish_fn(payload)?;

        let (lock, cv) = &*self.state;
        {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.initial_publish_completed = true;
            if st.stopped || self.stop.load(Ordering::Acquire) {
                st.stopped = true;
                st.pending_renewal_scheduled = false;
                return Ok(());
            }
            st.pending_renewal_scheduled = true;
        }

        loop {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            if st.stopped || self.stop.load(Ordering::Acquire) {
                st.pending_renewal_scheduled = false;
                return Ok(());
            }
            let (guard, timeout) = cv
                .wait_timeout(st, renew_interval)
                .unwrap_or_else(|e| e.into_inner());
            st = guard;
            if st.stopped || self.stop.load(Ordering::Acquire) {
                st.pending_renewal_scheduled = false;
                return Ok(());
            }
            if !timeout.timed_out() {
                continue;
            }
            drop(st);

            publish_fn(payload)?;

            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.renewal_count += 1;
            if st.stopped || self.stop.load(Ordering::Acquire) {
                st.pending_renewal_scheduled = false;
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_state::XdgPaths;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn share_and_invite_metadata_include_configured_custom_port() {
        let dir = std::env::temp_dir().join(format!("piulink-invite-port-{}", Uuid::new_v4()));
        let mut store = HostStateStore::open(XdgPaths::from_root(dir.clone())).unwrap();
        // Simulate active_port still on default while user configured a custom port.
        store.set_active_port(Some(48989)).unwrap();
        store.set_custom_port(Some(50123)).unwrap();

        let (_link, payload) = InviteManager::enable(&mut store).unwrap();
        assert_eq!(payload.http_port, 50123);
        assert_eq!(payload.custom_port, Some(50123));

        let status = InviteManager::status(&store);
        assert_eq!(status.http_port, 50123);
        assert_eq!(status.custom_port, Some(50123));

        let rebuilt = InviteManager::build_registration_payload(&store).unwrap();
        assert_eq!(rebuilt.http_port, 50123);
        assert_eq!(rebuilt.custom_port, Some(50123));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_retry_loop_respects_stop_signal_promptly() {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_trigger = stop.clone();
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_ref = attempts.clone();

        let started = Instant::now();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(35));
            stop_trigger.store(true, Ordering::SeqCst);
        });

        let outcome: StartupRetryOutcome<()> =
            run_startup_retry_loop(&stop, 20, Duration::from_secs(5), |_idx| {
                attempts_ref.fetch_add(1, Ordering::SeqCst);
                bail!("transient bind failure")
            });
        handle.join().unwrap();

        assert!(
            matches!(outcome, StartupRetryOutcome::Stopped),
            "stop signal during retry backoff must exit with StartupRetryOutcome::Stopped"
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "retry loop must not sleep through the full backoff once stopped"
        );
    }

    #[test]
    fn shutdown_racing_with_initial_publish_cancels_pending_invite_renewal() {
        let stop = Arc::new(AtomicBool::new(false));
        let controller = InviteRenewalController::new(stop);
        let controller_stopper = controller.clone();
        let publish_calls = Arc::new(AtomicUsize::new(0));
        let publish_calls_ref = publish_calls.clone();

        let payload = RendezvousRegistrationPayload {
            version: 1,
            host_fingerprint: "AB".repeat(32),
            owner_token: "TOK".to_string(),
            service_url: OFFICIAL_INVITE_SERVICE.to_string(),
            http_port: 50123,
            custom_port: Some(50123),
            ttl_secs: INVITE_TTL_SECS,
            generated_at_epoch_secs: 1,
        };

        let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();

        let worker_ctrl = controller.clone();
        let worker = std::thread::spawn(move || {
            worker_ctrl
                .run_publish_and_renew(&payload, Duration::from_millis(20), |_p| {
                    publish_calls_ref.fetch_add(1, Ordering::SeqCst);
                    let _ = entered_tx.send(());
                    let _ = release_rx.recv();
                    Ok(())
                })
                .unwrap();
        });

        // Wait until initial publish is in flight, then trigger shutdown concurrently.
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        controller_stopper.stop();
        release_tx.send(()).unwrap();

        worker.join().unwrap();
        assert_eq!(
            publish_calls.load(Ordering::SeqCst),
            1,
            "no renewal publish may fire after shutdown raced with initial publish"
        );
        assert!(!controller.has_pending_renewal());
        assert_eq!(controller.renewal_count(), 0);
    }
}
