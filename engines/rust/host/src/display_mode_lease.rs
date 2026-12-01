use crate::{
    display_release::DisplayRetry,
    engine_config::display_remap::{ModeChange, RefreshRate},
};
use anyhow::{ensure, Context, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, io, io::Write, mem::size_of, path::PathBuf, ptr::null_mut};
use windows_sys::Win32::{
    Devices::Display::*,
    Foundation::{ERROR_INSUFFICIENT_BUFFER, LUID},
};

#[derive(Clone)]
struct Topology {
    paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
struct ActiveMode {
    route: [u32; 6],
    size: [u32; 2],
    position: [i32; 2],
    orientation: [i32; 4],
    refresh: RefreshRate,
}

pub struct ModeLease {
    before: Topology,
    pending: PendingMode,
    recovery: ModeRecovery,
}

type DisplayTarget = [u32; 3];

#[derive(Default)]
pub(crate) struct ModeRetry(DisplayRetry<DisplayTarget>);

impl ModeRetry {
    /// Returns true when the journal has been resolved or no longer exists.
    pub fn attempt(&mut self, lease: Option<ModeLease>) -> Result<bool> {
        let (recovery, before, pending) = if let Some(lease) = lease {
            (lease.recovery, Some(lease.before), lease.pending)
        } else {
            let Some(recovery) = ModeRecovery::open_pending()? else {
                return Ok(true);
            };
            let Some(pending) = recovery.read()? else {
                return Ok(true);
            };
            (recovery, None, pending)
        };
        let devices = Topology::available_devices()?;
        if !self.0.should_attempt(&devices) {
            return Ok(false);
        }
        // A failed validation of Windows' own configuration means that CCD
        // is temporarily unavailable. Retry without waiting for a new device.
        validate_current_database()?;
        match recovery.restore(&pending, before) {
            Ok(()) => Ok(true),
            Err(error) => {
                self.0.wait_for_change(devices);
                Err(error)
            }
        }
    }
}

impl ModeLease {
    pub fn apply(
        output: Option<&str>,
        adapter: Option<&str>,
        change: ModeChange,
    ) -> Result<Option<Self>> {
        let recovery = ModeRecovery::lock(ModeRecovery::path()?)?;
        recovery.restore_interrupted()?;
        let (_, output) = super::capture_target(output, adapter)?
            .context("selected display is unavailable for mode remapping")?;
        let name = super::text(&output.desc.DeviceName);
        let before = Topology::read()?;
        let selected = before.find_source(&name)?;
        let baseline = before.active_modes()?;
        let original = baseline[selected];
        let size = change.resolution.unwrap_or(original.size);
        let refresh = change.refresh_rate.unwrap_or(original.refresh);
        ensure!(
            size[0] != 0 && size[1] != 0 && refresh.numerator != 0 && refresh.denominator != 0,
            "cannot apply a zero display mode"
        );
        if size == original.size && rate_matches(original.refresh, refresh) {
            return Ok(None);
        }

        let mut proposed = before.clone();
        proposed.change_mode(selected, size, refresh)?;
        proposed
            .write(SDC_VALIDATE)
            .context("validating the mapped display mode")?;
        let mut pending = PendingMode {
            baseline: baseline.clone(),
            selected,
            resolution: size,
            refresh,
            applied: None,
        };
        recovery.record(&pending)?;
        if Topology::read()?.active_modes()? != baseline {
            recovery.archive()?;
            anyhow::bail!("desktop changed during display mode validation");
        }
        if let Err(error) = proposed.write(SDC_APPLY) {
            if let Err(recovery_error) = recovery.restore_interrupted() {
                eprintln!("Display remapping recovery pending: {recovery_error:#}");
            }
            return Err(error).context("applying the mapped display mode");
        }
        let readback = Topology::read().and_then(|topology| topology.active_modes());
        match readback {
            Ok(applied) if matching_change(&baseline, &applied, selected, size, refresh) => {
                pending.applied = Some(applied);
                if let Err(error) = recovery.record(&pending) {
                    eprintln!("Display remapping exact readback could not be saved: {error:#}");
                }
                eprintln!(
                    "Display remapped: {name} {}x{} at {}/{} Hz",
                    size[0], size[1], refresh.numerator, refresh.denominator
                );
                Ok(Some(Self {
                    before,
                    pending,
                    recovery,
                }))
            }
            result => {
                if result
                    .as_ref()
                    .is_ok_and(|current| same_routes(&baseline, current))
                {
                    before
                        .write(SDC_APPLY)
                        .context("rolling back a mismatched display mode")?;
                    ensure!(
                        Topology::read()?.active_modes()? == baseline,
                        "display mode rollback readback did not match"
                    );
                    recovery.clear()?;
                }
                result.context("reading the mapped display mode")?;
                anyhow::bail!("Windows did not apply the requested display mode without changing other outputs")
            }
        }
    }

    pub(crate) fn restore(self) -> Result<()> {
        self.recovery.restore(&self.pending, Some(self.before))
    }

    pub(crate) fn still_applied(&self) -> bool {
        Topology::read()
            .and_then(|topology| topology.active_modes())
            .is_ok_and(|current| self.pending.owns(&current))
    }

    pub fn recover_pending() -> Result<()> {
        if let Some(recovery) = ModeRecovery::open_pending()? {
            recovery.restore_interrupted()?;
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
struct PendingMode {
    baseline: Vec<ActiveMode>,
    selected: usize,
    resolution: [u32; 2],
    refresh: RefreshRate,
    applied: Option<Vec<ActiveMode>>,
}

impl PendingMode {
    fn owns(&self, current: &[ActiveMode]) -> bool {
        if let Some(applied) = &self.applied {
            return current == applied;
        }
        matching_change(
            &self.baseline,
            current,
            self.selected,
            self.resolution,
            self.refresh,
        )
    }
}

struct ModeRecovery {
    _lock: fs::File,
    path: PathBuf,
}

impl ModeRecovery {
    fn path() -> Result<PathBuf> {
        Ok(PathBuf::from(std::env::var_os("LOCALAPPDATA").context("missing LocalAppData")?)
            .join("PiuLink")
            .join("RustDisplayModeRecovery")
            .join("mode.json"))
    }

    fn lock(path: PathBuf) -> Result<Self> {
        let directory = path.parent().context("missing display recovery directory")?;
        fs::create_dir_all(directory)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("mode.lock"))?;
        lock.try_lock_exclusive().context("display mode is owned by another Host")?;
        Ok(Self { _lock: lock, path })
    }

    fn open_pending() -> Result<Option<Self>> {
        let path = Self::path()?;
        path.try_exists()?.then(|| Self::lock(path)).transpose()
    }

    fn record(&self, pending: &PendingMode) -> Result<()> {
        let mut temporary = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
        serde_json::to_writer(&mut temporary, pending)?;
        temporary.flush()?;
        temporary.as_file().sync_all()?;
        temporary.persist(&self.path)?;
        Ok(())
    }

    fn clear(&self) -> Result<()> {
        fs::remove_file(&self.path)?;
        Ok(())
    }

    fn archive(&self) -> Result<()> {
        let leaf = format!("superseded-{}.json", uuid::Uuid::new_v4().simple());
        fs::rename(&self.path, self.path.with_file_name(leaf))?;
        eprintln!("Display remapping left the externally changed desktop in place");
        Ok(())
    }

    fn read(&self) -> Result<Option<PendingMode>> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    fn restore_interrupted(&self) -> Result<()> {
        if let Some(pending) = self.read()? {
            self.restore(&pending, None)?;
        }
        Ok(())
    }

    fn restore(&self, pending: &PendingMode, before: Option<Topology>) -> Result<()> {
        let original = pending
            .baseline
            .get(pending.selected)
            .context("invalid display recovery entry")?;
        let topology = Topology::read()?;
        let current = topology.active_modes()?;
        if current == pending.baseline {
            return self.clear();
        }
        if !pending.owns(&current) {
            let available = Topology::available_devices()?;
            ensure!(
                pending
                    .baseline
                    .iter()
                    .all(|mode| available.contains(&[mode.route[3], mode.route[4], mode.route[5]])),
                "waiting for a recorded display to become available"
            );
            return self.archive();
        }
        let proposed = if let Some(before) = before {
            before
        } else {
            let mut proposed = topology;
            proposed.change_mode(pending.selected, original.size, original.refresh)?;
            proposed
        };
        proposed.write(SDC_VALIDATE)?;
        ensure!(
            Topology::read()?.active_modes()? == current,
            "desktop changed during recovery"
        );
        proposed.write(SDC_APPLY)?;
        ensure!(
            Topology::read()?.active_modes()? == pending.baseline,
            "display mode recovery readback did not match"
        );
        self.clear()?;
        eprintln!("Display remapping recovered the previous output mode");
        Ok(())
    }
}

fn rate_matches(actual: RefreshRate, requested: RefreshRate) -> bool {
    if actual.denominator == 0 || requested.denominator == 0 {
        return false;
    }
    let left = u128::from(actual.numerator) * u128::from(requested.denominator);
    let right = u128::from(requested.numerator) * u128::from(actual.denominator);
    // Driver timing may differ slightly from a decimal rate printed by Windows.
    left.abs_diff(right) * 100 <= u128::from(actual.denominator) * u128::from(requested.denominator)
}

fn same_routes(before: &[ActiveMode], after: &[ActiveMode]) -> bool {
    before.len() == after.len() && before.iter().zip(after).all(|(a, b)| a.route == b.route)
}

fn matching_change(
    before: &[ActiveMode],
    after: &[ActiveMode],
    selected: usize,
    size: [u32; 2],
    refresh: RefreshRate,
) -> bool {
    same_routes(before, after)
        && before
            .iter()
            .zip(after)
            .enumerate()
            .all(|(index, (old, new))| {
                if index == selected {
                    old.position == new.position
                        && old.orientation[..2] == new.orientation[..2]
                        && new.size == size
                        && rate_matches(new.refresh, refresh)
                } else {
                    old == new
                }
            })
}

fn sdk(code: i32) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code).into())
    }
}

fn identity(adapter: LUID, id: u32) -> [u32; 3] {
    [adapter.LowPart, adapter.HighPart as u32, id]
}

fn validate_current_database() -> Result<()> {
    sdk(unsafe {
        SetDisplayConfig(0, null_mut(), 0, null_mut(), SDC_VALIDATE | SDC_USE_DATABASE_CURRENT)
    })
    .context("Windows display configuration is temporarily unavailable")
}

impl Topology {
    fn read() -> Result<Self> {
        Self::query(QDC_ONLY_ACTIVE_PATHS)
    }

    fn available_devices() -> Result<BTreeSet<DisplayTarget>> {
        Ok(Self::query(QDC_ALL_PATHS)?
            .paths
            .into_iter()
            .filter(|path| path.targetInfo.targetAvailable != 0)
            .map(|path| identity(path.targetInfo.adapterId, path.targetInfo.id))
            .collect())
    }

    fn query(flags: QUERY_DISPLAY_CONFIG_FLAGS) -> Result<Self> {
        for _ in 0..5 {
            // Query the non-virtual-aware representation. Its source and target
            // indices are plain indices in the returned mode array.
            let (mut paths, mut modes) = (0, 0);
            sdk(unsafe { GetDisplayConfigBufferSizes(flags, &mut paths, &mut modes) } as i32)?;
            let mut path_info = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
            let mut mode_info = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
            let status = unsafe {
                QueryDisplayConfig(
                    flags,
                    &mut paths,
                    path_info.as_mut_ptr(),
                    &mut modes,
                    mode_info.as_mut_ptr(),
                    null_mut(),
                )
            };
            if status == ERROR_INSUFFICIENT_BUFFER {
                continue;
            }
            sdk(status as i32)?;
            path_info.truncate(paths as usize);
            mode_info.truncate(modes as usize);
            return Ok(Self {
                paths: path_info,
                modes: mode_info,
            });
        }
        anyhow::bail!("Windows display layout is still changing")
    }

    fn find_source(&self, name: &str) -> Result<usize> {
        let mut selected = None;
        for (index, path) in self.paths.iter().enumerate() {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            source.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            };
            sdk(unsafe { DisplayConfigGetDeviceInfo(&mut source.header) })?;
            if super::text(&source.viewGdiDeviceName).eq_ignore_ascii_case(name) {
                ensure!(
                    selected.is_none(),
                    "the capture source drives more than one active display"
                );
                selected = Some(index);
            }
        }
        selected.context("the capture output has no active Windows display path")
    }

    fn source_index(&self, path: &DISPLAYCONFIG_PATH_INFO) -> Result<usize> {
        let index = unsafe { path.sourceInfo.Anonymous.modeInfoIdx } as usize;
        let mode = self.modes.get(index).context("missing source mode")?;
        ensure!(
            mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
                && identity(mode.adapterId, mode.id)
                    == identity(path.sourceInfo.adapterId, path.sourceInfo.id),
            "unexpected source mode identity"
        );
        Ok(index)
    }

    fn active_modes(&self) -> Result<Vec<ActiveMode>> {
        self.paths
            .iter()
            .map(|path| {
                let source = unsafe { self.modes[self.source_index(path)?].Anonymous.sourceMode };
                let target = &path.targetInfo;
                let timing = target.refreshRate;
                let s = identity(path.sourceInfo.adapterId, path.sourceInfo.id);
                let t = identity(target.adapterId, target.id);
                Ok(ActiveMode {
                    route: [s[0], s[1], s[2], t[0], t[1], t[2]],
                    size: [source.width, source.height],
                    position: [source.position.x, source.position.y],
                    orientation: [
                        target.rotation,
                        source.pixelFormat,
                        target.scaling,
                        target.scanLineOrdering,
                    ],
                    refresh: RefreshRate {
                        numerator: timing.Numerator,
                        denominator: timing.Denominator,
                    },
                })
            })
            .collect()
    }

    fn change_mode(&mut self, selected: usize, size: [u32; 2], refresh: RefreshRate) -> Result<()> {
        let source = self.source_index(&self.paths[selected])?;
        ensure!(
            self.paths
                .iter()
                .enumerate()
                .all(|(index, path)| index == selected
                    || (unsafe { path.sourceInfo.Anonymous.modeInfoIdx }) as usize != source),
            "display remapping cannot change a shared source mode"
        );
        let source = unsafe { &mut self.modes[source].Anonymous.sourceMode };
        [source.width, source.height] = size;
        let target_index = unsafe { self.paths[selected].targetInfo.Anonymous.modeInfoIdx };
        if let Some(mode) = self.modes.get(target_index as usize) {
            let target = &self.paths[selected].targetInfo;
            ensure!(
                mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET
                    && identity(mode.adapterId, mode.id) == identity(target.adapterId, target.id),
                "unexpected target mode identity"
            );
            self.modes.remove(target_index as usize);
            for path in &mut self.paths {
                let source = unsafe { &mut path.sourceInfo.Anonymous.modeInfoIdx };
                let target = unsafe { &mut path.targetInfo.Anonymous.modeInfoIdx };
                for index in [source, target] {
                    if *index > target_index && *index != u32::MAX {
                        *index -= 1;
                    }
                }
            }
        } else {
            ensure!(target_index == u32::MAX, "missing target mode");
        }
        let target = &mut self.paths[selected].targetInfo;
        // A supplied target mode would take precedence over refreshRate.
        // Keep the source and the other paths, and let CCD choose a matching video timing.
        target.Anonymous.modeInfoIdx = u32::MAX;
        target.refreshRate = DISPLAYCONFIG_RATIONAL {
            Numerator: refresh.numerator,
            Denominator: refresh.denominator,
        };
        Ok(())
    }

    fn write(&self, operation: SET_DISPLAY_CONFIG_FLAGS) -> Result<()> {
        sdk(unsafe {
            SetDisplayConfig(
                self.paths.len() as u32,
                self.paths.as_ptr(),
                self.modes.len() as u32,
                self.modes.as_ptr(),
                SDC_USE_SUPPLIED_DISPLAY_CONFIG | operation,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_owns_only_the_intended_or_committed_mode() {
        let refresh = RefreshRate { numerator: 60, denominator: 1 };
        let original = ActiveMode {
            route: [1, 2, 3, 4, 5, 6],
            size: [3840, 2160],
            position: [0, 0],
            orientation: [1, 4, 1, 1],
            refresh: RefreshRate { numerator: 160, denominator: 1 },
        };
        let other = ActiveMode {
            route: [7, 8, 9, 10, 11, 12],
            position: [-2560, 379],
            ..original
        };
        let mut pending = PendingMode {
            baseline: vec![original, other],
            selected: 0,
            resolution: [1920, 1080],
            refresh,
            applied: None,
        };
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("mode.json");
        let journal = ModeRecovery::lock(path.clone()).unwrap();
        assert!(ModeRecovery::lock(path.clone()).is_err());
        journal.record(&pending).unwrap();
        let applied = ActiveMode { size: pending.resolution, refresh, ..original };
        let moved = ActiveMode { position: [-2560, 0], ..other };
        let near_refresh = ActiveMode {
            refresh: RefreshRate { numerator: 60001, denominator: 1000 },
            ..applied
        };
        let recoverable: PendingMode = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(recoverable.owns(&[applied, other]));
        assert!(recoverable.owns(&[near_refresh, other]));
        assert!(!recoverable.owns(&[applied, moved]));
        assert!(!recoverable.owns(&[other, applied]));
        pending.applied = Some(vec![applied, other]);
        journal.record(&pending).unwrap();
        let committed: PendingMode = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(committed.owns(&[applied, other]));
        assert!(!committed.owns(&[near_refresh, other]));
        assert!(!committed.owns(&[applied, moved]));
        journal.archive().unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_mapped_mode_keeps_other_paths_and_preserves_fractional_timing() {
        let make_source = |id| DISPLAYCONFIG_MODE_INFO {
            infoType: DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
            id,
            Anonymous: DISPLAYCONFIG_MODE_INFO_0 {
                sourceMode: DISPLAYCONFIG_SOURCE_MODE {
                    width: 1920,
                    height: 1080,
                    ..Default::default()
                },
            },
            ..Default::default()
        };
        let make_path = |id| DISPLAYCONFIG_PATH_INFO {
            sourceInfo: DISPLAYCONFIG_PATH_SOURCE_INFO {
                id,
                Anonymous: DISPLAYCONFIG_PATH_SOURCE_INFO_0 { modeInfoIdx: id },
                ..Default::default()
            },
            targetInfo: DISPLAYCONFIG_PATH_TARGET_INFO {
                id,
                Anonymous: DISPLAYCONFIG_PATH_TARGET_INFO_0 {
                    modeInfoIdx: id + 2,
                },
                refreshRate: DISPLAYCONFIG_RATIONAL {
                    Numerator: 60,
                    Denominator: 1,
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let before = Topology {
            paths: vec![make_path(0), make_path(1)],
            modes: vec![
                make_source(0),
                make_source(1),
                DISPLAYCONFIG_MODE_INFO {
                    infoType: DISPLAYCONFIG_MODE_INFO_TYPE_TARGET,
                    ..Default::default()
                },
                DISPLAYCONFIG_MODE_INFO {
                    infoType: DISPLAYCONFIG_MODE_INFO_TYPE_TARGET,
                    id: 1,
                    ..Default::default()
                },
            ],
        };
        let mut updated = before.clone();
        let refresh = RefreshRate {
            numerator: 5994,
            denominator: 100,
        };
        updated.change_mode(1, [1280, 720], refresh).unwrap();
        let active = updated.active_modes().unwrap();
        assert!(matching_change(
            &before.active_modes().unwrap(),
            &active,
            1,
            [1280, 720],
            refresh
        ));
        assert_eq!(
            unsafe { updated.paths[1].targetInfo.Anonymous.modeInfoIdx },
            u32::MAX
        );
        assert!(rate_matches(
            RefreshRate {
                numerator: 60000,
                denominator: 1001
            },
            refresh
        ));
        assert!(!rate_matches(
            RefreshRate {
                numerator: 60,
                denominator: 1
            },
            refresh
        ));
        updated.paths[0].targetInfo.refreshRate.Numerator = 75;
        assert!(!matching_change(
            &before.active_modes().unwrap(),
            &updated.active_modes().unwrap(),
            1,
            [1280, 720],
            refresh
        ));
        updated.paths[0].sourceInfo.Anonymous.modeInfoIdx = 1;
        assert!(updated.change_mode(1, [1280, 720], refresh).is_err());
    }

    #[test]
    #[ignore = "requires the interactive Windows display desktop"]
    fn windows_validates_rebuilding_capture_timing_without_applying_it() {
        let (_, output) = super::super::capture_target(None, None).unwrap().unwrap();
        let descriptor = output.desc;
        let before = Topology::read().unwrap();
        let baseline = before.active_modes().unwrap();
        let index = before
            .find_source(&super::super::text(&descriptor.DeviceName))
            .unwrap();
        let current = baseline[index];
        let mut proposed = before.clone();
        before
            .write(SDC_VALIDATE)
            .context("validating the unchanged topology")
            .unwrap();
        proposed
            .change_mode(index, current.size, current.refresh)
            .unwrap();
        proposed
            .write(SDC_VALIDATE)
            .context("validating with the rebuilt capture timing")
            .unwrap();
        let alternative = [60, 120, 50, 30].into_iter().find(|&rate| {
            let rate = RefreshRate {
                numerator: rate,
                denominator: 1,
            };
            if rate_matches(current.refresh, rate) {
                return false;
            }
            let mut changed = before.clone();
            changed.change_mode(index, current.size, rate).unwrap();
            changed.write(SDC_VALIDATE).is_ok()
        });
        eprintln!(
            "Current capture timing: {}/{}, validated alternative: {alternative:?}",
            current.refresh.numerator, current.refresh.denominator
        );
        assert!(
            alternative.is_some(),
            "Windows did not validate an alternate refresh rate"
        );
        assert_eq!(Topology::read().unwrap().active_modes().unwrap(), baseline);
    }
}
