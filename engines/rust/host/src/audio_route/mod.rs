#[path = "../audio_display_context.rs"]
mod display_context;
pub(crate) use display_context::{recover_display_context, DisplayAudioContext};
#[cfg(target_arch = "x86_64")]
#[path = "../steam_speaker_package.rs"]
mod steam_package;

mod coordinator;
mod lease;
mod policy;
mod recovery;

#[allow(unused_imports)]
pub use coordinator::{AudioRouteCoordinator, AudioRouteLease, Route};
#[allow(unused_imports)]
pub use lease::OutputLease;
pub(crate) use policy::{require_silent_output, SilentOutputUnavailable, NO_SILENT_OUTPUT};
pub use recovery::{recover_on_start, recover_while_running};

#[allow(unused_imports)]
use lease::{restore_roles, wall_clock_ms, FormatChange, Pending};
use policy::{
    apply_format, device_format, matched, preferred_bits, set_default, virtual_endpoint, Devices,
    IPolicyConfig, POLICY_CLIENT, ROLES,
};
use recovery::{
    find_fallback_physical, recovery_path, retry_delayed, sanitize_previous_roles,
    schedule_restoration,
};
