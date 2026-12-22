use super::{display_context, OutputLease};
use anyhow::{ensure, Context, Result};
use std::{path::PathBuf, thread, time::Duration};
pub(super) fn recovery_path() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("missing LocalAppData")?)
            .join("PiuLink")
            .join("RustAudioRecovery")
            .join("route.json"),
    )
}

pub fn recover_on_start() -> Result<()> {
    let path = recovery_path()?;
    if !path.try_exists()? {
        return Ok(());
    }
    match recover_output_with_fallback(&path, None, false) {
        Ok(()) => Ok(()),
        Err(_) => recover_output_with_fallback(&path, None, true),
    }
}

fn is_virtual_speaker(device: &[String; 4]) -> bool {
    const PATTERNS: [&str; 7] = [
        "piulink 虚拟扬声器",
        "piulink virtual speakers",
        "piulinkspeaker",
        "steam streaming speakers",
        "steamstreamingspeakers",
        "cable input",
        "voicemeeter input",
    ];
    device[1..=3].iter().any(|field| {
        let lower = field.to_lowercase();
        PATTERNS.iter().any(|pat| lower.contains(pat))
    })
}

pub(super) fn find_fallback_physical(inventory: &[[String; 4]], target_id: &str) -> Option<String> {
    inventory
        .iter()
        .find(|d| d[0] != target_id && !is_virtual_speaker(d))
        .map(|d| d[0].clone())
}

pub(super) fn sanitize_previous_roles(previous: &mut [String; 3], target: &str, inventory: &[[String; 4]]) {
    let replacement = find_fallback_physical(inventory, target);
    for role in previous.iter_mut() {
        let is_poisoned = role == target
            || inventory
                .iter()
                .find(|d| d[0] == *role)
                .is_some_and(is_virtual_speaker);
        if is_poisoned {
            if let Some(ref physical) = replacement {
                *role = physical.clone();
            }
        }
    }
}

// Only the long-lived Host starts a retry worker. One-shot recovery helpers
// must report their actual result before the supervisor terminates the job.
pub fn recover_while_running() -> Result<()> {
    let path = recovery_path()?;
    if !path.try_exists()? {
        return Ok(());
    }
    let mut lease = OutputLease::lock_path(path)?;
    restore_or_schedule(
        &mut lease,
        |lease| display_context::com(|| lease.restore()),
        schedule_restoration,
    )
}

fn restore_or_schedule(
    lease: &mut OutputLease,
    restore: impl FnOnce(&mut OutputLease) -> Result<()>,
    schedule: impl FnOnce(PathBuf, String),
) -> Result<()> {
    if lease.pending()?.is_none() {
        return Ok(());
    }
    let Err(error) = restore(lease) else {
        return Ok(());
    };
    let Some(mut pending) = lease.pending()? else {
        return Err(error);
    };
    let generation = match pending.generation.clone() {
        Some(id) => id,
        None => {
            // Older journals have no generation. Bind retries to this record
            // under the route lock before another Host can acquire it.
            let id = uuid::Uuid::new_v4().to_string();
            pending.generation = Some(id.clone());
            lease.write_pending(&pending, true)?;
            id
        }
    };
    schedule(lease.path.clone(), generation);
    Err(error)
}

pub(super) fn schedule_restoration(path: PathBuf, id: String) {
    if let Err(error) = thread::Builder::new()
        .name("audio-output-restore".into())
        .spawn(move || retry_restoration(&path, &id))
    {
        eprintln!("Audio: could not schedule output restoration: {error}");
    }
}

fn recover_output(path: &std::path::Path, generation: Option<&str>) -> Result<()> {
    recover_output_with_fallback(path, generation, false)
}

fn recover_output_with_fallback(
    path: &std::path::Path,
    generation: Option<&str>,
    allow_unplugged_fallback: bool,
) -> Result<()> {
    let mut lease = OutputLease::lock_path(path.to_owned())?;
    display_context::com(|| lease.restore_matching(generation, allow_unplugged_fallback))
}

const RESTORE_RETRIES: usize = 15;
const RESTORE_INTERVAL: Duration = Duration::from_secs(2);

fn retry_restoration(path: &std::path::Path, generation: &str) {
    let result = retry_delayed(thread::sleep, || recover_output(path, Some(generation)));
    if let Err(error) = result {
        if let Err(fallback_error) = recover_output_with_fallback(path, Some(generation), true) {
            eprintln!("Audio: output restoration still pending: {error}; fallback failed: {fallback_error}");
        }
    }
}

pub(super) fn retry_delayed(
    mut sleep: impl FnMut(Duration),
    mut attempt: impl FnMut() -> Result<()>,
) -> Result<()> {
    for _ in 1..RESTORE_RETRIES {
        sleep(RESTORE_INTERVAL);
        if attempt().is_ok() {
            return Ok(());
        }
    }
    sleep(RESTORE_INTERVAL);
    attempt()
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    use super::super::*;
    use crate::engine_config::AudioSinks;
    use std::sync::Arc;

    #[test]
    fn driver_crash_recovery_uses_only_the_new_steam_adapter_and_owned_roles() -> Result<()> {
        let mut intent = pending_restore();
        intent.driver_wait_until_ms = Some(5000);
        intent.target.clear();
        intent.previous = ["before-console", "before-media", ""].map(str::to_owned);
        let mut restored: Pending = serde_json::from_slice(&serde_json::to_vec(&intent)?)?;
        let mut inventory = vec![["other", "Steam Streaming Speakers", "", "another vendor"].map(str::to_owned)];
        assert!(restored.find_installed_driver_target(&inventory, 4999).is_err());
        assert!(!restored.find_installed_driver_target(&inventory, 5000)?);
        inventory.push(["steam", "Speakers", "", "Steam Streaming Speakers"].map(str::to_owned));
        assert!(restored.find_installed_driver_target(&inventory, 5000)?);
        let current = std::cell::RefCell::new(["steam", "user-choice", "steam"].map(str::to_owned));
        restore_roles(&mut restored, |i| Ok(current.borrow()[i].clone()), |i, id| {
            current.borrow_mut()[i] = id.to_owned();
            Ok(())
        }, |_| Ok(()), |_| Ok(true), || None, false)?;
        assert_eq!(current.into_inner(), ["before-console", "user-choice", "steam"]);
        Ok(())
    }

    #[test]
    fn unplugged_original_endpoint_retries_before_falling_back_without_poisoning() {
        let current = std::cell::RefCell::new(["virtual", "virtual", "virtual"].map(str::to_owned));
        let mut pending = Pending {
            generation: Some("gen-1".into()),
            driver_wait_until_ms: None,
            previous: ["unplugged-bt", "unplugged-bt", "unplugged-bt"].map(str::to_owned),
            linked: Default::default(),
            target: "virtual".into(),
            format: None,
        };
        // Initial restore defers when the original endpoint is temporarily unplugged (e.g. waking HDMI monitor).
        assert!(restore_roles(
            &mut pending,
            |i| Ok(current.borrow()[i].clone()),
            |_, _| anyhow::bail!("should not set unavailable endpoint on initial pass"),
            |_| Ok(()),
            |id| Ok(id != "unplugged-bt"),
            || Some("physical-speakers".into()),
            false,
        )
        .is_err());
        assert_eq!(pending.previous, ["unplugged-bt", "unplugged-bt", "unplugged-bt"]);
        // Once fallback is allowed (retry budget exhausted or new stream starting), recover cleanly.
        restore_roles(
            &mut pending,
            |i| Ok(current.borrow()[i].clone()),
            |i, id| {
                current.borrow_mut()[i] = id.to_owned();
                Ok(())
            },
            |_| Ok(()),
            |id| Ok(id != "unplugged-bt"),
            || Some("physical-speakers".into()),
            true,
        )
        .unwrap();
        assert_eq!(
            current.into_inner(),
            ["physical-speakers", "physical-speakers", "physical-speakers"]
        );

        let still_virtual = std::cell::RefCell::new(["virtual", "virtual", "virtual"].map(str::to_owned));
        let mut no_fallback = Pending {
            generation: Some("gen-2".into()),
            driver_wait_until_ms: None,
            previous: ["unplugged-bt", "unplugged-bt", "unplugged-bt"].map(str::to_owned),
            linked: Default::default(),
            target: "virtual".into(),
            format: None,
        };
        restore_roles(
            &mut no_fallback,
            |i| Ok(still_virtual.borrow()[i].clone()),
            |_, _| anyhow::bail!("should not set unplugged endpoint"),
            |_| Ok(()),
            |_| Ok(false),
            || None,
            true,
        )
        .unwrap();
        assert!(no_fallback.previous.iter().all(String::is_empty));
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    #[ignore = "requires an explicitly provisioned disposable Windows Sandbox"]
    fn sandbox_steam_speaker_factory_and_role_readback() -> Result<()> {
        ensure!(std::env::var("USERNAME")? == "WDAGUtilityAccount", "sandbox required");
        let mode = std::env::var("PIULINK_QA_STEAM_FACTORY")?;
        ensure!(matches!(mode.as_str(), "absent" | "disabled" | "tampered" | "enabled" | "repeat"), "unexpected QA input");
        display_context::com(|| {
            let devices = Devices::open()?;
            let before = display_context::read_defaults(&devices)?;
            let available_before = matched(&devices.endpoints()?, "Steam Streaming Speakers", true).is_some();
            let package = steam_package::vendor_directory()?.join("SteamStreamingSpeakers.inf");
            ensure!(package.try_exists()? == (mode != "absent"), "unexpected package presence");
            let config = if mode == "disabled" { "install_steam_audio_drivers = disabled" } else { "" };
            let route = Route {
                sinks: AudioSinks::read(config), local_playback: true, continuous: false,
                ownership: Arc::new(AudioRouteCoordinator::default()),
            };
            let started = std::time::Instant::now();
            drop(route.acquire(2)?);
            let elapsed = started.elapsed().as_millis();
            let available_after = matched(&devices.endpoints()?, "Steam Streaming Speakers", true).is_some();
            ensure!(display_context::read_defaults(&devices)? == before, "actual default roles changed");
            ensure!(!recovery_path()?.try_exists()?, "driver restore journal remains");
            println!("factory={mode}, elapsed_ms={elapsed}, active Steam before={available_before}, after={available_after}, verified all default roles, journal retired");
            Ok(())
        })
    }

    fn pending_restore() -> Pending {
        Pending {
            generation: None,
            driver_wait_until_ms: None,
            previous: ["speaker", "monitor", "headset"].map(str::to_owned),
            target: "virtual".into(),
            linked: Default::default(),
            format: None,
        }
    }

    #[test]
    fn independent_roles_recover_while_another_output_is_unplugged() {
        use std::cell::RefCell;
        let mut pending = pending_restore();
        let current = RefCell::new(["virtual", "virtual", "manual"].map(str::to_owned));
        let mut apply = |plugged_in: bool| {
            restore_roles(
                &mut pending,
                |i| Ok(current.borrow()[i].clone()),
                |i, id| {
                    ensure!(i != 0 || plugged_in, "speaker unplugged");
                    current.borrow_mut()[i] = id.to_owned();
                    Ok(())
                },
                |_| Ok(()),
                |_| Ok(true),
                || None,
                false,
            )
        };
        assert!(apply(false).is_err());
        assert_eq!(*current.borrow(), ["virtual", "monitor", "manual"]);
        apply(true).unwrap();
        assert_eq!(*current.borrow(), ["speaker", "monitor", "manual"]);
    }

    #[test]
    fn restoring_linked_defaults_reinstates_an_independent_user_choice() {
        use std::cell::RefCell;
        let current = RefCell::new(["virtual", "virtual", "manual"].map(str::to_owned));
        restore_roles(
            &mut pending_restore(),
            |i| Ok(current.borrow()[i].clone()),
            |i, id| {
                current.borrow_mut()[i] = id.into();
                if i == 0 {
                    current.borrow_mut()[2] = id.into();
                }
                Ok(())
            },
            |_| Ok(()),
            |_| Ok(true),
            || None,
            false,
        )
        .unwrap();
        assert_eq!(*current.borrow(), ["speaker", "monitor", "manual"]);
    }

    #[test]
    fn linked_partial_write_is_recoverable_after_process_restart() -> Result<()> {
        use std::cell::RefCell;
        let mut pending = pending_restore();
        let current = RefCell::new(["virtual", "virtual", "manual"].map(str::to_owned));
        let saved = RefCell::new(None);
        assert!(restore_roles(
            &mut pending,
            |i| Ok(current.borrow()[i].clone()),
            |i, id| {
                ensure!(i == 0, "remaining endpoint unavailable");
                *current.borrow_mut() = std::array::from_fn(|_| id.to_owned());
                Ok(())
            },
            |state| {
                *saved.borrow_mut() = Some(serde_json::to_vec(state)?);
                Ok(())
            },
            |_| Ok(true),
            || None,
            false,
        )
        .is_err());
        let mut restarted = serde_json::from_slice(&saved.into_inner().unwrap())?;
        assert_eq!(*current.borrow(), ["speaker", "speaker", "speaker"]);
        // An independent choice made after the failure takes precedence.
        current.borrow_mut()[1] = "bluetooth".into();
        restore_roles(
            &mut restarted,
            |i| Ok(current.borrow()[i].clone()),
            |i, id| {
                current.borrow_mut()[i] = id.into();
                Ok(())
            },
            |_| Ok(()),
            |_| Ok(true),
            || None,
            false,
        )?;
        assert_eq!(*current.borrow(), ["speaker", "bluetooth", "manual"]);
        Ok(())
    }

    #[test]
    fn legacy_startup_failure_assigns_a_generation_before_scheduling() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("route.json");
        let mut lease = OutputLease::lock_path(path.clone())?;
        let pending = pending_restore();
        lease.write_pending(&pending, false)?;
        let mut id = None;
        assert!(restore_or_schedule(
            &mut lease,
            |_| anyhow::bail!("speaker absent"),
            |p, next| {
                assert_eq!(p, path);
                id = Some(next);
            }
        )
        .is_err());
        assert!(id.is_some());
        let stored = lease.pending()?.unwrap();
        assert_eq!(stored.generation, id);
        assert_eq!(stored.previous, pending.previous);
        assert_eq!(stored.target, pending.target);
        restore_or_schedule(&mut lease, |_| Ok(()), |_, _| panic!("unexpected retry"))?;
        Ok(())
    }

    #[test]
    fn reselecting_virtual_output_preserves_later_external_choices() {
        let mut pending = Pending {
            generation: None,
            driver_wait_until_ms: None,
            previous: ["speakers", "speakers", "headset"].map(str::to_owned),
            linked: Default::default(),
            target: "virtual".into(),
            format: None,
        };
        assert!(!pending.remember_external_roles(&["virtual"; 3].map(str::to_owned)));
        assert!(pending.remember_external_roles(&["virtual", "virtual", "monitor"].map(str::to_owned)));
        // Repeating the same external role must not report a state change (avoids redundant disk fsyncs).
        assert!(!pending.remember_external_roles(&["virtual", "virtual", "monitor"].map(str::to_owned)));
        assert!(pending.remember_external_roles(&["headphones", "headphones", "virtual"].map(str::to_owned)));
        assert!(!pending.remember_external_roles(&["headphones", "headphones", "virtual"].map(str::to_owned)));
        assert!(!pending.remember_external_roles(&["virtual"; 3].map(str::to_owned)));
        assert_eq!(pending.previous, ["headphones", "headphones", "monitor"]);
    }

    #[test]
    fn all_roles_match_fast_path_requires_non_empty_target_and_all_three_roles() {
        assert!(lease::all_roles_match(
            &["virtual", "virtual", "virtual"].map(str::to_owned),
            "virtual"
        ));
        assert!(!lease::all_roles_match(
            &["virtual", "speakers", "virtual"].map(str::to_owned),
            "virtual"
        ));
        assert!(!lease::all_roles_match(
            &["", "", ""].map(str::to_owned),
            ""
        ));
    }

    #[test]
    fn interrupted_format_change_remembers_both_owned_formats() {
        let interrupted = FormatChange {
            original: vec![10],
            selected: vec![12],
            before_apply: Some(vec![11]),
        };
        let stored = serde_json::to_vec(&interrupted).unwrap();
        let recovered: FormatChange = serde_json::from_slice(&stored).unwrap();
        assert!(recovered.owns(&[11]));
        assert!(recovered.owns(&[12]));
        assert!(!recovered.owns(&[13]));
        let legacy: FormatChange = serde_json::from_str(r#"{"original":[10],"selected":[11]}"#).unwrap();
        assert!(legacy.owns(&[11]));
        assert!(!legacy.owns(&[12]));
    }

    #[test]
    fn delayed_restoration_uses_the_original_retry_budget() {
        use std::cell::Cell;
        for successful_attempt in [Some(1), Some(5), Some(15), None] {
            let time = Cell::new(Duration::ZERO);
            let mut attempts = 0;
            let result = retry_delayed(
                |duration| time.set(time.get() + duration),
                || {
                    attempts += 1;
                    assert_eq!(time.get(), Duration::from_secs(2 * attempts));
                    ensure!(successful_attempt == Some(attempts), "endpoint unavailable");
                    Ok(())
                },
            );
            assert_eq!(result.is_ok(), successful_attempt.is_some());
            assert_eq!(attempts, successful_attempt.unwrap_or(15));
        }
    }

    #[test]
    fn delayed_restoration_cannot_take_over_a_new_journal_or_an_active_lease() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("route.json");
        let mut new = OutputLease::lock_path(path.clone())?;
        let pending = Pending {
            generation: Some("new".into()),
            driver_wait_until_ms: None,
            previous: ["speaker".into(), "multimedia".into(), "communications".into()],
            linked: Default::default(),
            target: "virtual".into(),
            format: None,
        };
        new.record(&pending)?;
        assert!(recover_output(&path, Some("expired")).is_err());
        // Keep the simulated acquisition from trying to change Windows endpoints.
        new.owned = false;
        drop(new);
        let mut check = OutputLease::lock_path(path.clone())?;
        check.restore_matching(Some("expired"), false)?;
        assert_eq!(check.pending()?.unwrap().generation, pending.generation);
        Ok(())
    }

    #[test]
    fn virtual_speaker_detection_sanitization_and_physical_fallback() {
        let ep = |id: &str, friendly: &str, desc: &str, iface: &str| {
            [id.into(), friendly.into(), desc.into(), iface.into()]
        };
        let piulink_zh = ep("id-v1", "PiuLink 虚拟扬声器 (PiuLink)", "desc", "iface");
        let piulink_en = ep("id-v2", "Speakers (PiuLink Virtual Speakers)", "desc", "iface");
        let steam = ep("id-v3", "Speakers", "desc", "Steam Streaming Speakers");
        let vbcable = ep("id-v4", "CABLE Input (VB-Audio Virtual Cable)", "desc", "iface");
        let voicemeeter = ep("id-v5", "VoiceMeeter Input (VB-Audio)", "desc", "iface");
        let physical = ep("id-real", "Speakers (Realtek High Definition Audio)", "Realtek", "Audio");

        for virt in [&piulink_zh, &piulink_en, &steam, &vbcable, &voicemeeter] {
            assert!(is_virtual_speaker(virt), "expected virtual: {virt:?}");
        }
        assert!(!is_virtual_speaker(&physical));

        let inventory = [piulink_zh, steam, vbcable, physical.clone()];
        assert_eq!(
            find_fallback_physical(&inventory, "id-v1"),
            Some("id-real".to_string())
        );
        assert_eq!(
            find_fallback_physical(&inventory[..3], "id-v1"),
            None
        );

        let mut previous = [
            "id-v1".to_string(),
            "id-v3".to_string(),
            "id-other-physical".to_string(),
        ];
        sanitize_previous_roles(&mut previous, "id-v1", &inventory);
        assert_eq!(
            previous,
            [
                "id-real".to_string(),
                "id-real".to_string(),
                "id-other-physical".to_string(),
            ]
        );
    }
}
