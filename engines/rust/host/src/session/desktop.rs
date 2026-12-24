use crate::{
    display_modes::StreamDisplayMode,
    engine_config::{display_preparation::Preparation, display_remap::ModeChange, VideoSettings},
    Query,
};
use anyhow::anyhow;
use std::sync::{Arc, Mutex, Weak};

#[derive(Clone)]
pub(super) struct DesktopRoute {
    pub(super) output: Option<String>,
    pub(super) display: Option<NativeDisplay>,
    pub(super) local_playback: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct NativeDisplay {
    pub(super) mode: Option<ModeChange>,
    pub(super) hdr: Option<bool>,
    pub(super) preparation: Option<Preparation>,
}

impl NativeDisplay {
    pub(super) fn for_launch(video: &VideoSettings, output: Option<&str>, prepared: bool, q: &Query) -> Option<Self> {
        if prepared {
            return None;
        }
        let Some(options) = &video.display_mode else {
            // Disabled configuration retains the coordinator's normal recovery path.
            return Some(Self::default());
        };
        if video.output.is_some() && output.is_none() {
            eprintln!("Display configuration skipped: configured output is not available");
            return None;
        }
        let sops = q.get("sops")
            .and_then(|value| value.parse::<i32>().ok())
            .is_some_and(|value| value != 0);
        let mode = match options.as_ref().map_err(|error| anyhow!("{error:#}"))
            .and_then(|options| options.resolve_launch(q.get("mode").map(String::as_str), sops))
        {
            Ok(mode) => mode,
            Err(error) => {
                // A failed configuration must also leave an earlier session's recovery pending.
                eprintln!("Display configuration skipped: {error:#}");
                return None;
            }
        };
        Some(Self {
            mode,
            hdr: video.display_hdr.requested(q.get("hdrmode").map(String::as_str), false),
            preparation: video.display_preparation.filter(|choice| *choice != Preparation::Verify),
        })
    }
}

pub(super) struct SharedDesktop {
    access: Mutex<DesktopAccess>,
    // Publish the lease's final owner before the capture feeds can disappear.
    pub(super) _mode: Option<StreamDisplayMode>,
    feeds: Arc<crate::shared_capture::CaptureFeeds>,
}

struct DesktopAccess {
    route: DesktopRoute,
    users: usize,
    switching: bool,
}

pub(crate) struct DesktopLease(pub(super) Arc<SharedDesktop>);

// A worker finishing after disconnect must not keep the display mode leased.
pub(crate) struct DesktopCaptureChange(Weak<SharedDesktop>);

impl DesktopLease {
    pub(super) fn new(route: DesktopRoute, mode: Option<StreamDisplayMode>) -> Self {
        Self(Arc::new(SharedDesktop {
            access: Mutex::new(DesktopAccess {
                route,
                users: 1,
                switching: false,
            }),
            _mode: mode,
            feeds: Arc::default(),
        }))
    }

    pub(super) fn share(group: Arc<SharedDesktop>) -> Option<(Self, DesktopRoute)> {
        let route = {
            let mut access = group.access.lock().unwrap_or_else(|e| e.into_inner());
            if access.switching || access.users == 0 {
                return None;
            }
            access.users = access.users.checked_add(1)?;
            access.route.clone()
        };
        Some((Self(group), route))
    }

    pub(crate) fn begin_capture_change(&self) -> Option<DesktopCaptureChange> {
        let mut access = self.0.access.lock().unwrap_or_else(|e| e.into_inner());
        if access.users != 1 || access.switching {
            return None;
        }
        access.switching = true;
        Some(DesktopCaptureChange(Arc::downgrade(&self.0)))
    }

    pub(crate) fn feeds(&self) -> &Arc<crate::shared_capture::CaptureFeeds> {
        &self.0.feeds
    }

    pub(crate) fn first_frame_sent(&self) {
        if let Some(mode) = &self.0._mode {
            mode.first_frame_sent();
        }
    }

    pub(super) fn bind_capture(&self) {
        if let Some(mode) = &self.0._mode {
            mode.bind_capture(&self.0.feeds);
        }
    }
}

impl Drop for DesktopLease {
    fn drop(&mut self) {
        let mut access = self.0.access.lock().unwrap_or_else(|e| e.into_inner());
        access.users = access.users.saturating_sub(1);
    }
}

impl DesktopCaptureChange {
    pub(crate) fn switched(self, output: String) {
        if let Some(group) = self.0.upgrade() {
            group
                .access
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .route
                .output = Some(output);
        }
    }
}

impl Drop for DesktopCaptureChange {
    fn drop(&mut self) {
        if let Some(group) = self.0.upgrade() {
            group
                .access
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .switching = false;
        }
    }
}
