use super::context::CompanionContext;
use super::enumeration::enumerate_displays;
use super::types::*;
use crate::display_topology::{
    has_available_virtual_target, MANAGED_VIRTUAL_DISPLAY_ID,
};
use crate::virtual_devices::inspect_vdd;

pub(super) fn capture_key_hex(windows_name: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(windows_name.as_bytes());
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub(super) fn curated_virtual_resolutions() -> Vec<CompanionResolution> {
    vec![
        CompanionResolution { width: 1280, height: 720 },
        CompanionResolution { width: 1920, height: 1080 },
        CompanionResolution { width: 1920, height: 1200 },
        CompanionResolution { width: 2560, height: 1440 },
        CompanionResolution { width: 2560, height: 1600 },
        CompanionResolution { width: 3840, height: 2160 },
        CompanionResolution { width: 1440, height: 2160 },
    ]
}

pub(super) fn curated_virtual_refresh_rates() -> Vec<u32> {
    vec![30, 60, 90, 120, 144, 165, 240, 360, 480]
}

pub(super) fn curated_virtual_modes() -> Vec<CompanionDisplayMode> {
    let mut modes = Vec::new();
    for res in curated_virtual_resolutions() {
        for fps in curated_virtual_refresh_rates() {
            modes.push(CompanionDisplayMode {
                width: res.width,
                height: res.height,
                fps,
            });
        }
    }
    modes
}

pub(super) fn utc_rfc3339_plus_secs(offset_secs: i64) -> String {
    let dt = time::OffsetDateTime::now_utc() + time::Duration::seconds(offset_secs);
    dt.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

pub(super) fn topology_epoch_hex(displays: &[CompanionDisplay]) -> String {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(displays).unwrap_or_default();
    let digest = Sha256::digest(&bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02X}"));
    }
    out
}

pub(super) fn compute_virtual_compatibility(
    displays: &[CompanionDisplay],
) -> (Vec<CompanionResolution>, Vec<u32>) {
    let non_managed_virtuals: Vec<&CompanionDisplay> = displays
        .iter()
        .filter(|d| {
            d.is_virtual
                && !d.device_id.eq_ignore_ascii_case(MANAGED_VIRTUAL_DISPLAY_ID)
                && !d.modes.is_empty()
        })
        .collect();
    if non_managed_virtuals.is_empty() {
        return (curated_virtual_resolutions(), curated_virtual_refresh_rates());
    }

    let mut common_modes: Vec<CompanionDisplayMode> = non_managed_virtuals[0].modes.clone();
    for d in &non_managed_virtuals[1..] {
        common_modes.retain(|m| d.modes.contains(m));
    }
    if common_modes.is_empty() {
        return (curated_virtual_resolutions(), curated_virtual_refresh_rates());
    }

    let mut resolutions: Vec<CompanionResolution> = Vec::new();
    for m in &common_modes {
        let r = CompanionResolution {
            width: m.width,
            height: m.height,
        };
        if !resolutions.contains(&r) {
            resolutions.push(r);
        }
    }
    let mut rates: Vec<u32> = Vec::new();
    for m in &common_modes {
        if !rates.contains(&m.fps) {
            rates.push(m.fps);
        }
    }
    rates.retain(|&rate| {
        resolutions.iter().all(|res| {
            common_modes
                .iter()
                .any(|m| m.width == res.width && m.height == res.height && m.fps == rate)
        })
    });
    if rates.is_empty() {
        rates = curated_virtual_refresh_rates();
    }
    (resolutions, rates)
}

pub(super) fn build_inventory_inner(
    host_fingerprint: &str,
    selected_ids: &[String],
    exclusive_display: bool,
    managed_override: Option<crate::stream_admin::VirtualDisplayStatus>,
) -> DisplayInventoryResponse {
    let mut displays = enumerate_displays();

    let vdd = inspect_vdd(None);
    let managed_status = managed_override
        .or_else(|| crate::stream_admin::virtual_display_status(Some(host_fingerprint)).ok());
    let (managed_available, managed_enabled) = match managed_status {
        Some(st) => (st.available || vdd.installed, st.enabled || vdd.enabled),
        None => (vdd.installed, vdd.enabled),
    };

    if managed_available {
        if let Some(pos) = displays.iter().position(|d| d.is_virtual) {
            displays[pos].device_id = MANAGED_VIRTUAL_DISPLAY_ID.to_string();
            displays[pos].name = "Super Screen".to_string();
            if displays[pos].modes.is_empty() {
                displays[pos].modes = curated_virtual_modes();
            }
            let entry = displays.remove(pos);
            displays.insert(0, entry);
        } else {
            displays.insert(
                0,
                CompanionDisplay {
                    capture_index: 0,
                    device_id: MANAGED_VIRTUAL_DISPLAY_ID.to_string(),
                    name: "Super Screen".to_string(),
                    windows_name: String::new(),
                    session_output_key: None,
                    bounds: None,
                    width: 1920,
                    height: 1080,
                    refresh_rate: 60,
                    is_primary: false,
                    is_virtual: true,
                    scale_percent: None,
                    scale_options: Vec::new(),
                    modes: curated_virtual_modes(),
                    is_selected: false,
                },
            );
        }
        for (idx, d) in displays.iter_mut().enumerate() {
            d.capture_index = idx as u32;
        }
    }

    if !selected_ids.is_empty() {
        for d in &mut displays {
            d.is_selected = selected_ids.iter().any(|id| {
                id.eq_ignore_ascii_case(&d.device_id)
                    || (!d.windows_name.is_empty() && id.eq_ignore_ascii_case(&d.windows_name))
            });
        }
    }

    let virtual_display_available =
        managed_available || displays.iter().any(|d| d.is_virtual) || has_available_virtual_target();
    let (virtual_resolutions, virtual_refresh_rates) = compute_virtual_compatibility(&displays);
    let supports_session_output_keys =
        displays.iter().any(|d| d.session_output_key.is_some()) || cfg!(windows);
    let observed_at = utc_rfc3339_plus_secs(0);
    let topology_epoch = topology_epoch_hex(&displays);

    DisplayInventoryResponse {
        version: 1,
        host_fingerprint: host_fingerprint.to_string(),
        virtual_display_available,
        exclusive_display,
        supports_session_displays: true,
        supports_session_output_keys,
        supports_virtual_desktop_resize: true,
        supports_window_gathering: true,
        supports_display_scaling: true,
        virtual_resolutions,
        virtual_refresh_rates,
        observed_at,
        topology_epoch,
        managed_virtual_display: managed_available.then(|| ManagedVirtualDisplayInfo {
            device_id: MANAGED_VIRTUAL_DISPLAY_ID.to_string(),
            enabled: managed_enabled,
        }),
        displays,
    }
}

pub(super) fn build_inventory(host_fingerprint: &str, selected_ids: &[String]) -> DisplayInventoryResponse {
    build_inventory_inner(host_fingerprint, selected_ids, false, None)
}

pub(super) fn build_inventory_with_context(
    ctx: &CompanionContext,
    selected_override: Option<&str>,
) -> DisplayInventoryResponse {
    let selected_guard = ctx
        .selected_display_id
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut selected_ids: Vec<String> = Vec::new();
    if let Some(id) = selected_override {
        selected_ids.push(id.to_string());
    } else if let Some(id) = selected_guard.as_ref() {
        selected_ids.push(id.clone());
    }
    drop(selected_guard);

    let exclusive = *ctx
        .exclusive_display
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        || ctx
            .recovery
            .as_ref()
            .and_then(|r| r.load_pending())
            .is_some_and(|e| e.super_screen_active);

    build_inventory_inner(&ctx.host_fingerprint, &selected_ids, exclusive, None)
}

