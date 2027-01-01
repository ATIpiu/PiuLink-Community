use super::*;
use crate::companion::CompanionDisplay;
use crate::recovery::SavedMonitorMode;
use anyhow::{bail, Result};
use std::mem::size_of;

const QDC_ALL_PATHS: u32 = 1;
const QDC_ONLY_ACTIVE_PATHS: u32 = 2;
const QDC_DATABASE_CURRENT: u32 = 4;
const DISPLAYCONFIG_PATH_ACTIVE: u32 = 1;
const DISPLAYCONFIG_PATH_MODE_IDX_INVALID: u32 = u32::MAX;
const DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE: u32 = 1;
const DISPLAYCONFIG_MODE_INFO_TYPE_TARGET: u32 = 2;

const SDC_USE_DATABASE_CURRENT: u32 = 0x0F;
const SDC_TOPOLOGY_SUPPLIED: u32 = 0x10;
const SDC_USE_SUPPLIED_DISPLAY_CONFIG: u32 = 0x20;
const SDC_VALIDATE: u32 = 0x40;
const SDC_APPLY: u32 = 0x80;
const SDC_NO_OPTIMIZATION: u32 = 0x100;
const SDC_ALLOW_CHANGES: u32 = 0x400;
const SDC_ALLOW_PATH_ORDER_CHANGES: u32 = 0x2000;

const DEVICE_INFO_GET_SOURCE_NAME: u32 = 1;
const DEVICE_INFO_GET_TARGET_NAME: u32 = 2;
const DEVICE_INFO_GET_ADAPTER_NAME: u32 = 4;
const DEVICE_INFO_GET_DPI_SCALE: i32 = -3;
const DEVICE_INFO_SET_DPI_SCALE: i32 = -4;

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Luid {
    low_part: u32,
    high_part: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PathSourceInfo {
    adapter_id: Luid,
    id: u32,
    mode_info_idx: u32,
    status_flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PathTargetInfo {
    adapter_id: Luid,
    id: u32,
    mode_info_idx: u32,
    output_technology: u32,
    rotation: u32,
    scaling: u32,
    refresh_num: u32,
    refresh_den: u32,
    scan_line_ordering: u32,
    target_available: i32,
    status_flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PathInfo {
    source: PathSourceInfo,
    target: PathTargetInfo,
    flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct ModeInfo {
    info_type: u32,
    id: u32,
    adapter_id: Luid,
    pub(super) data: [u64; 6],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DeviceHeader {
    info_type: u32,
    size: u32,
    adapter_id: Luid,
    id: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DpiDeviceHeader {
    info_type: i32,
    size: u32,
    adapter_id: Luid,
    id: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DpiScaleGet {
    header: DpiDeviceHeader,
    min_relative: i32,
    cur_relative: i32,
    max_relative: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DpiScaleSet {
    header: DpiDeviceHeader,
    scale_relative: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SourceNamePacket {
    header: DeviceHeader,
    view_gdi_device_name: [u16; 32],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TargetNamePacket {
    header: DeviceHeader,
    flags: u32,
    output_technology: u32,
    edid_mfg_id: u16,
    edid_prod_code_id: u16,
    connector_instance: u32,
    monitor_friendly_device_name: [u16; 64],
    monitor_device_path: [u16; 128],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AdapterNamePacket {
    header: DeviceHeader,
    adapter_device_path: [u16; 128],
}

#[link(name = "user32")]
extern "system" {
    fn GetDisplayConfigBufferSizes(
        flags: u32,
        num_path_array_elements: *mut u32,
        num_mode_info_array_elements: *mut u32,
    ) -> i32;
    fn QueryDisplayConfig(
        flags: u32,
        num_path_array_elements: *mut u32,
        path_array: *mut PathInfo,
        num_mode_info_array_elements: *mut u32,
        mode_info_array: *mut ModeInfo,
        current_topology_id: *mut u32,
    ) -> i32;
    fn SetDisplayConfig(
        num_path_array_elements: u32,
        path_array: *const PathInfo,
        num_mode_info_array_elements: u32,
        mode_info_array: *const ModeInfo,
        flags: u32,
    ) -> i32;
    fn DisplayConfigGetDeviceInfo(request_packet: *mut u8) -> i32;
    fn DisplayConfigSetDeviceInfo(set_packet: *const u8) -> i32;
}

fn utf16_slice_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().to_string()
}

fn read_topology(flags: u32) -> Option<(Vec<PathInfo>, Vec<ModeInfo>)> {
    const MAX_DISPLAY_PATHS: u32 = 4096;
    const MAX_DISPLAY_MODES: u32 = 65536;

    let mut num_paths: u32 = 0;
    let mut num_modes: u32 = 0;
    if unsafe { GetDisplayConfigBufferSizes(flags, &mut num_paths, &mut num_modes) } != 0 {
        return None;
    }
    if num_paths > MAX_DISPLAY_PATHS || num_modes > MAX_DISPLAY_MODES {
        return None;
    }
    let mut paths: Vec<PathInfo> = Vec::new();
    paths.try_reserve_exact(num_paths as usize).ok()?;
    paths.resize(num_paths as usize, unsafe { std::mem::zeroed() });
    let mut modes: Vec<ModeInfo> = Vec::new();
    modes.try_reserve_exact(num_modes as usize).ok()?;
    modes.resize(num_modes as usize, unsafe { std::mem::zeroed() });
    let rc = unsafe {
        QueryDisplayConfig(
            flags,
            &mut num_paths,
            paths.as_mut_ptr(),
            &mut num_modes,
            modes.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    };
    if rc != 0 {
        return None;
    }
    paths.truncate(num_paths as usize);
    modes.truncate(num_modes as usize);
    Some((paths, modes))
}

fn get_source_name(path: &PathInfo) -> String {
    let mut pkt: SourceNamePacket = unsafe { std::mem::zeroed() };
    pkt.header = DeviceHeader {
        info_type: DEVICE_INFO_GET_SOURCE_NAME,
        size: size_of::<SourceNamePacket>() as u32,
        adapter_id: path.source.adapter_id,
        id: path.source.id,
    };
    if unsafe { DisplayConfigGetDeviceInfo(&mut pkt as *mut _ as *mut u8) } != 0 {
        return String::new();
    }
    utf16_slice_to_string(&pkt.view_gdi_device_name)
}

fn get_target_names(path: &PathInfo) -> (String, String) {
    let mut pkt: TargetNamePacket = unsafe { std::mem::zeroed() };
    pkt.header = DeviceHeader {
        info_type: DEVICE_INFO_GET_TARGET_NAME,
        size: size_of::<TargetNamePacket>() as u32,
        adapter_id: path.target.adapter_id,
        id: path.target.id,
    };
    if unsafe { DisplayConfigGetDeviceInfo(&mut pkt as *mut _ as *mut u8) } != 0 {
        return (String::new(), String::new());
    }
    (
        utf16_slice_to_string(&pkt.monitor_friendly_device_name),
        utf16_slice_to_string(&pkt.monitor_device_path),
    )
}

fn get_adapter_device_path(adapter: Luid) -> String {
    let mut pkt: AdapterNamePacket = unsafe { std::mem::zeroed() };
    pkt.header = DeviceHeader {
        info_type: DEVICE_INFO_GET_ADAPTER_NAME,
        size: size_of::<AdapterNamePacket>() as u32,
        adapter_id: adapter,
        id: 0,
    };
    if unsafe { DisplayConfigGetDeviceInfo(&mut pkt as *mut _ as *mut u8) } != 0 {
        return String::new();
    }
    utf16_slice_to_string(&pkt.adapter_device_path)
}

fn is_mttvdd_path(path: &PathInfo) -> bool {
    let (friendly, dev_path) = get_target_names(path);
    let adapter_path = get_adapter_device_path(path.target.adapter_id);
    let combined = format!(
        "{} {} {}",
        friendly.to_ascii_lowercase(),
        dev_path.to_ascii_lowercase(),
        adapter_path.to_ascii_lowercase(),
    );
    combined.contains("mttvdd")
        || combined.contains("mtt1337")
        || combined.contains("vdd by mtt")
        || combined.contains("piulink virtual display")
        || combined.contains("root#display#piulink")
        || combined.contains("piulink")
}

pub fn has_available_mttvdd_target_impl() -> bool {
    let Some((paths, _)) = read_topology(QDC_ALL_PATHS) else {
        return false;
    };
    paths
        .iter()
        .any(|p| p.target.target_available != 0 && is_mttvdd_path(p))
}

fn is_virtual_path(path: &PathInfo) -> bool {
    let (friendly, dev_path) = get_target_names(path);
    let adapter_path = get_adapter_device_path(path.target.adapter_id);
    let combined = format!(
        "{} {} {}",
        friendly.to_ascii_lowercase(),
        dev_path.to_ascii_lowercase(),
        adapter_path.to_ascii_lowercase()
    );
    combined.contains("mttvdd")
        || combined.contains("mtt1337")
        || combined.contains("vdd by mtt")
        || combined.contains("piulink")
        || combined.contains("root#display#")
        || combined.contains("indirectdsp#")
        || combined.contains("virtual")
        || combined.contains("idd")
        || combined.contains("indirect display")
        || combined.contains("parsec")
        || combined.contains("orayidd")
        || combined.contains("gameviewer")
        || combined.contains("honor")
        || combined.contains("sunshine")
        || combined.contains("apollo")
        || combined.contains("amyuni")
        || combined.contains("spacedesk")
        || combined.contains("mumu")
}

fn is_known_physical_path(path: &PathInfo) -> bool {
    let (_, dev_path) = get_target_names(path);
    !dev_path.trim().is_empty() && !is_virtual_path(path)
}

pub fn capture_hardware_monitor_scales_impl(
    primary_windows_name: Option<&str>,
) -> (Option<String>, Vec<(String, u32)>) {
    let Some((paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
        return (None, Vec::new());
    };
    let mut primary_path = None;
    let mut scales = Vec::new();
    for p in paths {
        if !is_known_physical_path(&p) {
            continue;
        }
        let win_name = get_source_name(&p);
        let (_, dev_path) = get_target_names(&p);
        if win_name.is_empty() || dev_path.is_empty() {
            continue;
        }
        if primary_windows_name.is_some_and(|pw| pw.eq_ignore_ascii_case(&win_name)) {
            primary_path = Some(dev_path.clone());
        }
        if let Some(info) = get_display_scale_impl(&win_name) {
            if !scales.iter().any(|(existing, _): &(String, u32)| {
                existing.eq_ignore_ascii_case(&dev_path)
            }) {
                scales.push((dev_path, info.current_percent));
            }
        }
    }
    (primary_path, scales)
}

pub fn capture_hardware_monitor_modes_impl(
    displays: &[CompanionDisplay],
) -> Vec<SavedMonitorMode> {
    let Some((paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
        return Vec::new();
    };
    let mut modes: Vec<SavedMonitorMode> = Vec::new();
    for p in paths {
        if !is_known_physical_path(&p) {
            continue;
        }
        let win_name = get_source_name(&p);
        let (_, dev_path) = get_target_names(&p);
        if win_name.is_empty() || dev_path.is_empty() {
            continue;
        }
        if modes
            .iter()
            .any(|existing| existing.monitor_device_path.eq_ignore_ascii_case(&dev_path))
        {
            continue;
        }
        let resolved = displays
            .iter()
            .find(|d| {
                !d.is_virtual
                    && d.windows_name.eq_ignore_ascii_case(&win_name)
                    && d.width > 0
                    && d.height > 0
            })
            .map(|d| (d.width, d.height, d.refresh_rate))
            .or_else(|| {
                capture_desktop_mode(&win_name)
                    .ok()
                    .map(|s| (s.width, s.height, s.fps))
            });
        if let Some((width, height, refresh_rate)) = resolved {
            if width > 0 && height > 0 {
                let (position_x, position_y) = get_display_position_impl(&win_name)
                    .map(|(x, y)| (Some(x), Some(y)))
                    .unwrap_or((None, None));
                modes.push(SavedMonitorMode {
                    monitor_device_path: dev_path,
                    windows_name: win_name,
                    width,
                    height,
                    refresh_rate,
                    position_x,
                    position_y,
                });
            }
        }
    }
    modes
}

pub fn get_display_position_impl(win_name: &str) -> Option<(i32, i32)> {
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS,
    };
    let wide = super::mode_ops::to_wide_null(win_name);
    let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
    dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
    if unsafe { EnumDisplaySettingsW(wide.as_ptr(), ENUM_CURRENT_SETTINGS, &mut dm) } == 0 {
        return None;
    }
    let pos = unsafe { dm.Anonymous1.Anonymous2.dmPosition };
    Some((pos.x, pos.y))
}

pub fn set_display_positions_impl(positions: &[(String, i32, i32)]) -> bool {
    use windows_sys::Win32::Graphics::Gdi::{
        ChangeDisplaySettingsExW, EnumDisplaySettingsW, CDS_NORESET, CDS_UPDATEREGISTRY,
        DEVMODEW, DISP_CHANGE_SUCCESSFUL, DM_POSITION, ENUM_CURRENT_SETTINGS,
    };
    let mut any_changed = false;
    let mut all_ok = true;
    for (win_name, target_x, target_y) in positions {
        let wide = super::mode_ops::to_wide_null(win_name);
        let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if unsafe { EnumDisplaySettingsW(wide.as_ptr(), ENUM_CURRENT_SETTINGS, &mut dm) } == 0 {
            all_ok = false;
            continue;
        }
        let pos = unsafe { dm.Anonymous1.Anonymous2.dmPosition };
        if pos.x == *target_x && pos.y == *target_y {
            continue;
        }
        dm.Anonymous1.Anonymous2.dmPosition.x = *target_x;
        dm.Anonymous1.Anonymous2.dmPosition.y = *target_y;
        dm.dmFields = DM_POSITION;
        let rc = unsafe {
            ChangeDisplaySettingsExW(
                wide.as_ptr(),
                &dm,
                std::ptr::null_mut(),
                CDS_UPDATEREGISTRY,
                std::ptr::null(),
            )
        };
        if rc == DISP_CHANGE_SUCCESSFUL {
            any_changed = true;
        } else {
            all_ok = false;
        }
    }
    let _ = any_changed;
    all_ok
}

pub fn monitor_path_for_windows_name_impl(windows_name: &str) -> Option<String> {
    let (paths, _) = read_topology(QDC_ONLY_ACTIVE_PATHS)?;
    for p in paths {
        if get_source_name(&p).eq_ignore_ascii_case(windows_name) {
            let (_, dev_path) = get_target_names(&p);
            if !dev_path.is_empty() {
                return Some(dev_path);
            }
        }
    }
    None
}

pub fn windows_name_for_monitor_path_impl(monitor_path: &str) -> Option<String> {
    let (paths, _) = read_topology(QDC_ONLY_ACTIVE_PATHS)?;
    for p in paths {
        let (_, dev_path) = get_target_names(&p);
        if dev_path.eq_ignore_ascii_case(monitor_path) {
            let win_name = get_source_name(&p);
            if !win_name.is_empty() {
                return Some(win_name);
            }
        }
    }
    None
}

pub fn get_display_scale_impl(windows_name: &str) -> Option<DisplayScaleInfo> {
    let (paths, _) = read_topology(QDC_ONLY_ACTIVE_PATHS)?;
    let path = paths
        .into_iter()
        .find(|p| get_source_name(p).eq_ignore_ascii_case(windows_name))?;
    let mut pkt = DpiScaleGet {
        header: DpiDeviceHeader {
            info_type: DEVICE_INFO_GET_DPI_SCALE,
            size: size_of::<DpiScaleGet>() as u32,
            adapter_id: path.source.adapter_id,
            id: path.source.id,
        },
        min_relative: 0,
        cur_relative: 0,
        max_relative: 0,
    };
    if unsafe { DisplayConfigGetDeviceInfo(&mut pkt as *mut _ as *mut u8) } != 0 {
        return None;
    }
    Some(compute_dpi_scale_info(
        pkt.min_relative,
        pkt.cur_relative,
        pkt.max_relative,
    ))
}

pub fn set_display_scale_impl(windows_name: &str, scale_percent: u32) -> Result<bool> {
    let Some((paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
        return Ok(false);
    };
    let Some(path) = paths
        .into_iter()
        .find(|p| get_source_name(p).eq_ignore_ascii_case(windows_name))
    else {
        return Ok(false);
    };
    let Some(current) = get_display_scale_impl(windows_name) else {
        return Ok(false);
    };
    let scale_percent = if current.supported_percents.contains(&scale_percent) {
        scale_percent
    } else if let Some(&clamped) = current
        .supported_percents
        .iter()
        .min_by_key(|&&p| p.abs_diff(scale_percent))
    {
        clamped
    } else {
        bail!("This display does not support {scale_percent}% scale");
    };
    if current.current_percent == scale_percent {
        return Ok(true);
    }
    let selected_idx = DPI_SCALE_PERCENTS
        .iter()
        .position(|&p| p == scale_percent)
        .ok_or_else(|| anyhow::anyhow!("Unsupported scale {scale_percent}"))? as i32;
    let rec_idx = DPI_SCALE_PERCENTS
        .iter()
        .position(|&p| p == current.recommended_percent)
        .ok_or_else(|| anyhow::anyhow!("Unknown recommended scale"))? as i32;

    let pkt = DpiScaleSet {
        header: DpiDeviceHeader {
            info_type: DEVICE_INFO_SET_DPI_SCALE,
            size: size_of::<DpiScaleSet>() as u32,
            adapter_id: path.source.adapter_id,
            id: path.source.id,
        },
        scale_relative: selected_idx - rec_idx,
    };
    let rc = unsafe { DisplayConfigSetDeviceInfo(&pkt as *const _ as *const u8) };
    if rc != 0 {
        bail!("DisplayConfigSetDeviceInfo failed with Win32 error {rc}");
    }
    for _ in 0..10 {
        if let Some(check) = get_display_scale_impl(windows_name) {
            if check.current_percent == scale_percent {
                return Ok(true);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Ok(false)
}

pub fn has_available_virtual_target_impl() -> bool {
    let Some((paths, _)) = read_topology(QDC_ALL_PATHS) else {
        return false;
    };
    paths
        .iter()
        .any(|p| p.target.target_available != 0 && is_virtual_path(p))
}

pub fn has_known_physical_display_impl() -> bool {
    let Some((paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
        return false;
    };
    paths.iter().any(is_known_physical_path)
}

pub fn active_monitor_friendly_names_impl() -> Vec<(String, String)> {
    let Some((paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
        return Vec::new();
    };
    paths
        .iter()
        .filter_map(|p| {
            let src = get_source_name(p);
            let (friendly, _) = get_target_names(p);
            let trimmed = friendly.trim();
            if src.is_empty() || trimmed.is_empty() {
                None
            } else {
                Some((src, trimmed.to_string()))
            }
        })
        .collect()
}

pub fn active_session_output_keys_impl() -> Vec<(String, String)> {
    let Some((paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
        return Vec::new();
    };
    paths
        .iter()
        .filter_map(|p| {
            let src = get_source_name(p);
            let (_, dev_path) = get_target_names(p);
            if src.is_empty() || dev_path.is_empty() {
                None
            } else {
                Some((src, output_key(&dev_path)))
            }
        })
        .collect()
}

pub fn disable_display_impl(windows_name: &str) -> Result<bool> {
    let Some((active_paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
        bail!("output_unavailable: failed to query active display topology");
    };
    let mut remaining =
        plan_disable_display(active_paths, windows_name, |p| get_source_name(p))?;
    for path in &mut remaining {
        path.flags |= DISPLAYCONFIG_PATH_ACTIVE;
        path.source.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        path.target.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
    }
    let val = unsafe {
        SetDisplayConfig(
            remaining.len() as u32,
            remaining.as_ptr(),
            0,
            std::ptr::null(),
            SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VALIDATE | SDC_ALLOW_CHANGES,
        )
    };
    if val != 0 {
        bail!("SetDisplayConfig validate failed with error {val}");
    }
    let app = unsafe {
        SetDisplayConfig(
            remaining.len() as u32,
            remaining.as_ptr(),
            0,
            std::ptr::null(),
            SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_APPLY | SDC_ALLOW_CHANGES,
        )
    };
    if app != 0 {
        bail!("SetDisplayConfig apply failed with error {app}");
    }
    Ok(true)
}

pub fn activate_exclusive_display_impl(
    windows_name: &str,
    virtual_only: bool,
) -> Result<bool> {
    let (active_paths, active_modes) = read_topology(QDC_ONLY_ACTIVE_PATHS).unwrap_or_default();
    if !windows_name.trim().is_empty()
        && active_paths.len() == 1
        && get_source_name(&active_paths[0]).eq_ignore_ascii_case(windows_name)
    {
        return Ok(true);
    }
    let Some((all_paths, _)) = read_topology(QDC_ALL_PATHS) else {
        return Ok(false);
    };

    let mut exact_active_match: Option<PathInfo> = None;
    let mut candidates: Vec<PathInfo> = Vec::new();
    if !windows_name.trim().is_empty() {
        // Match the exact currently active path for `windows_name` first so we isolate
        // the exact physical/virtual monitor target rather than another target sharing
        // the same GPU source ID in `QDC_ALL_PATHS`.
        // Fall back to any active path matching `windows_name` even if a third-party
        // virtual/headless driver is not in `is_virtual_path` or leaves `target_available == 0`.
        let exact_active = active_paths
            .iter()
            .find(|p| {
                p.target.target_available != 0
                    && get_source_name(p).eq_ignore_ascii_case(windows_name)
                    && (!virtual_only || is_virtual_path(p))
            })
            .or_else(|| {
                active_paths
                    .iter()
                    .find(|p| get_source_name(p).eq_ignore_ascii_case(windows_name))
            });
        if let Some(exact_active) = exact_active {
            exact_active_match = Some(*exact_active);
            candidates.push(*exact_active);
            for p in &all_paths {
                if p.target.target_available != 0
                    && p.target.adapter_id == exact_active.target.adapter_id
                    && p.target.id == exact_active.target.id
                    && (!virtual_only || is_virtual_path(p))
                {
                    candidates.push(*p);
                }
            }
        } else {
            candidates = all_paths
                .iter()
                .filter(|p| {
                    p.target.target_available != 0
                        && get_source_name(p).eq_ignore_ascii_case(windows_name)
                        && (!virtual_only || is_virtual_path(p))
                })
                .cloned()
                .collect();
            if candidates.is_empty() && virtual_only {
                candidates = all_paths
                    .iter()
                    .filter(|p| {
                        p.target.target_available != 0
                            && get_source_name(p).eq_ignore_ascii_case(windows_name)
                    })
                    .cloned()
                    .collect();
            }
        }
    }
    if candidates.is_empty() && virtual_only {
        candidates = all_paths
            .iter()
            .filter(|p| p.target.target_available != 0 && is_mttvdd_path(p))
            .cloned()
            .collect();
        if candidates.is_empty() {
            candidates = all_paths
                .into_iter()
                .filter(|p| p.target.target_available != 0 && is_virtual_path(p))
                .collect();
        }
    }
    if candidates.is_empty() {
        return Ok(false);
    }

    // Preserve the active monitor's live source/target ModeInfo when isolating it so
    // Windows CCD does not revert the display to a stale single-monitor fallback mode
    // (such as 1366x768) in mixed-resolution multi-monitor setups.
    if let Some(mut preserved) = exact_active_match {
        let mut preserved_modes: Vec<ModeInfo> = Vec::with_capacity(2);
        let src_idx = preserved.source.mode_info_idx;
        let tgt_idx = preserved.target.mode_info_idx;
        if src_idx != DISPLAYCONFIG_PATH_MODE_IDX_INVALID {
            if let Some(mut src_mode) = active_modes.get(src_idx as usize).copied() {
                if src_mode.info_type == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
                    set_source_mode_position(&mut src_mode, 0, 0);
                    preserved.source.mode_info_idx = preserved_modes.len() as u32;
                    preserved_modes.push(src_mode);
                } else {
                    preserved.source.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
                }
            } else {
                preserved.source.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            }
        }
        if tgt_idx != DISPLAYCONFIG_PATH_MODE_IDX_INVALID {
            if let Some(tgt_mode) = active_modes.get(tgt_idx as usize).copied() {
                if tgt_mode.info_type == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET {
                    preserved.target.mode_info_idx = preserved_modes.len() as u32;
                    preserved_modes.push(tgt_mode);
                } else {
                    preserved.target.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
                }
            } else {
                preserved.target.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            }
        }
        if !preserved_modes.is_empty() {
            preserved.flags |= DISPLAYCONFIG_PATH_ACTIVE;
            let route = [preserved];
            let val = unsafe {
                SetDisplayConfig(
                    1,
                    route.as_ptr(),
                    preserved_modes.len() as u32,
                    preserved_modes.as_ptr(),
                    SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VALIDATE | SDC_ALLOW_CHANGES,
                )
            };
            if val == 0 {
                let app = unsafe {
                    SetDisplayConfig(
                        1,
                        route.as_ptr(),
                        preserved_modes.len() as u32,
                        preserved_modes.as_ptr(),
                        SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_APPLY | SDC_ALLOW_CHANGES,
                    )
                };
                if app == 0 {
                    return Ok(true);
                }
            }
        }
    }

    let mut last_val_err = None;
    for mut path in candidates {
        path.flags |= DISPLAYCONFIG_PATH_ACTIVE;
        path.source.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        path.target.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;

        let route = [path];
        let val = unsafe {
            SetDisplayConfig(
                1,
                route.as_ptr(),
                0,
                std::ptr::null(),
                SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VALIDATE | SDC_ALLOW_CHANGES,
            )
        };
        if val != 0 {
            last_val_err = Some(val);
            continue;
        }
        let app = unsafe {
            SetDisplayConfig(
                1,
                route.as_ptr(),
                0,
                std::ptr::null(),
                SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_APPLY | SDC_ALLOW_CHANGES,
            )
        };
        if app != 0 {
            bail!("SetDisplayConfig apply failed with error {app}");
        }
        return Ok(true);
    }
    if let Some(err) = last_val_err {
        bail!("SetDisplayConfig validate failed with error {err}");
    }
    Ok(false)
}

pub(super) fn source_mode_position(m: &ModeInfo) -> (i32, i32) {
    let x = (m.data[1] >> 32) as u32 as i32;
    let y = (m.data[2] & 0xFFFF_FFFF) as u32 as i32;
    (x, y)
}

pub(super) fn set_source_mode_position(m: &mut ModeInfo, x: i32, y: i32) {
    m.data[1] = (m.data[1] & 0x0000_0000_FFFF_FFFF) | ((x as u32 as u64) << 32);
    m.data[2] = (m.data[2] & 0xFFFF_FFFF_0000_0000) | (y as u32 as u64);
}

pub(super) fn shift_source_mode_positions(modes: &mut [ModeInfo], ox: i32, oy: i32) {
    for m in modes.iter_mut() {
        if m.info_type == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
            let (x, y) = source_mode_position(m);
            set_source_mode_position(m, x.wrapping_sub(ox), y.wrapping_sub(oy));
        }
    }
}

pub fn set_primary_by_windows_name_impl(target_win_name: &str) -> bool {
    let Some((paths, mut modes)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
        return false;
    };
    let Some(target_path) = paths
        .iter()
        .find(|p| get_source_name(p).eq_ignore_ascii_case(target_win_name))
    else {
        return false;
    };
    let source_mode = if target_path.source.mode_info_idx != DISPLAYCONFIG_PATH_MODE_IDX_INVALID
    {
        modes
            .get(target_path.source.mode_info_idx as usize)
            .filter(|m| m.info_type == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
    } else {
        None
    }
    .or_else(|| {
        modes.iter().find(|m| {
            m.info_type == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
                && m.adapter_id == target_path.source.adapter_id
                && m.id == target_path.source.id
        })
    });
    let Some(target_mode) = source_mode else {
        return false;
    };
    let (ox, oy) = source_mode_position(target_mode);
    if ox == 0 && oy == 0 {
        return true;
    }
    shift_source_mode_positions(&mut modes, ox, oy);
    // Never pass SDC_SAVE_TO_DATABASE here: stream recovery must restore runtime
    // topology without overwriting the user's permanent Windows CCD database.
    let rc = unsafe {
        SetDisplayConfig(
            paths.len() as u32,
            paths.as_ptr(),
            modes.len() as u32,
            modes.as_ptr(),
            SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_APPLY | SDC_ALLOW_CHANGES,
        )
    };
    rc == 0
}

pub fn active_physical_monitor_paths_impl() -> Vec<String> {
    let Some((paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for p in paths {
        if !is_known_physical_path(&p) {
            continue;
        }
        let (_, dev_path) = get_target_names(&p);
        if !dev_path.is_empty()
            && !out
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(&dev_path))
        {
            out.push(dev_path);
        }
    }
    out
}

pub fn available_physical_monitor_paths_impl() -> Vec<String> {
    let Some((paths, _)) = read_topology(QDC_ALL_PATHS) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for p in paths {
        if p.target.target_available == 0 || !is_known_physical_path(&p) {
            continue;
        }
        let (_, dev_path) = get_target_names(&p);
        if !dev_path.is_empty()
            && !out
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(&dev_path))
        {
            out.push(dev_path);
        }
    }
    out
}

pub fn has_inactive_available_physical_target_impl() -> bool {
    let Some((all_paths, _)) = read_topology(QDC_ALL_PATHS) else {
        return false;
    };
    let active_target_paths: Vec<String> = read_topology(QDC_ONLY_ACTIVE_PATHS)
        .map(|(paths, _)| {
            paths
                .iter()
                .map(|p| get_target_names(p).1)
                .filter(|s| !s.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();
    all_paths.iter().any(|p| {
        if p.target.target_available == 0 || !is_known_physical_path(p) {
            return false;
        }
        let (_, dev_path) = get_target_names(p);
        !dev_path.trim().is_empty()
            && !active_target_paths
                .iter()
                .any(|active| active.eq_ignore_ascii_case(&dev_path))
    })
}

pub fn restore_available_physical_displays_impl() -> bool {
    restore_available_physical_displays_with_primary_impl(None)
}

/// Restores all available physical displays while detaching any virtual display.
///
/// Strategy (generic for all Windows multi-monitor setups):
/// 1. Order candidate physical paths so `preferred_primary_path` (if provided) is
///    placed FIRST (`route[0]`), instead of raw GPU `source.id = 0` order.
/// 2. Prefer `SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_PATH_ORDER_CHANGES` FIRST so Windows
///    loads the user's exact saved primary monitor, relative layout, resolutions, and
///    per-monitor DPI scales from its persistent CCD database without synthesizing a
///    fresh `route[0]`-at-`(0,0)` layout or overwriting the CCD database.
/// 3. Fall back to `SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES` (without
///    `SDC_NO_OPTIMIZATION`) only if Windows' CCD database does not have an entry for
///    this monitor combination; because `route[0]` is already the preferred primary,
///    even the fallback avoids promoting a secondary monitor to `(0, 0)`.
pub(super) fn prioritize_primary_paths<T, F>(
    items: &mut [T],
    preferred_primary_path: Option<&str>,
    mut get_path: F,
) where
    F: FnMut(&T) -> String,
{
    let Some(pref) = preferred_primary_path
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    items.sort_by_key(|item| {
        if get_path(item).eq_ignore_ascii_case(pref) {
            0u8
        } else {
            1u8
        }
    });
}

fn is_path_active_in(path: &PathInfo, active_paths: &[PathInfo]) -> bool {
    (path.flags & DISPLAYCONFIG_PATH_ACTIVE) != 0
        || active_paths.iter().any(|a| {
            a.source.adapter_id == path.source.adapter_id
                && a.source.id == path.source.id
                && a.target.adapter_id == path.target.adapter_id
                && a.target.id == path.target.id
        })
}

fn select_unique_source_routes<F>(
    mut candidates: Vec<PathInfo>,
    active_paths: &[PathInfo],
    preferred_primary_path: Option<&str>,
    mut get_dev_path: F,
) -> (Vec<PathInfo>, Vec<String>)
where
    F: FnMut(&PathInfo) -> String,
{
    // Prefer already-active (source, target) bindings before arbitrary inactive QDC_ALL_PATHS
    // entries so inactive monitors cannot steal a source currently driving an active monitor
    // in 3+ monitor / hybrid-GPU topologies. Within each tier, keep preferred_primary_path first.
    prioritize_primary_paths(&mut candidates, preferred_primary_path, &mut get_dev_path);
    candidates.sort_by_key(|p| !is_path_active_in(p, active_paths));

    // Group by target device path, assigning unique sources.
    let mut route: Vec<PathInfo> = Vec::new();
    let mut seen_targets: Vec<String> = Vec::new();
    let mut used_sources: Vec<(u32, i32, u32)> = Vec::new();
    for mut p in candidates {
        let dev_path = get_dev_path(&p);
        if seen_targets.iter().any(|t| t.eq_ignore_ascii_case(&dev_path)) {
            continue;
        }
        let src_key = (
            p.source.adapter_id.low_part,
            p.source.adapter_id.high_part,
            p.source.id,
        );
        if used_sources.contains(&src_key) {
            continue;
        }
        seen_targets.push(dev_path);
        used_sources.push(src_key);
        p.flags |= DISPLAYCONFIG_PATH_ACTIVE;
        p.source.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        p.target.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        route.push(p);
    }

    // Place the saved primary physical monitor at route[0] even when it was previously inactive.
    prioritize_primary_paths(&mut route, preferred_primary_path, &mut get_dev_path);
    (route, seen_targets)
}

pub fn restore_available_physical_displays_with_primary_impl(
    preferred_primary_path: Option<&str>,
) -> bool {
    restore_expected_physical_displays_with_primary_impl(preferred_primary_path, &[])
}

pub fn restore_expected_physical_displays_with_primary_impl(
    preferred_primary_path: Option<&str>,
    expected_paths: &[&str],
) -> bool {
    let active_paths = read_topology(QDC_ONLY_ACTIVE_PATHS)
        .map(|(paths, _)| paths)
        .unwrap_or_default();
    let Some((all_paths, _)) = read_topology(QDC_ALL_PATHS) else {
        return false;
    };
    let mut physical: Vec<PathInfo> = all_paths
        .into_iter()
        .filter(|p| p.target.target_available != 0 && is_known_physical_path(p))
        .collect();
    if physical.is_empty() {
        return false;
    }

    let mut filtered_to_expected = false;
    if !expected_paths.is_empty() {
        let matched_expected: Vec<PathInfo> = physical
            .iter()
            .filter(|p| {
                let (_, dev_path) = get_target_names(p);
                expected_paths
                    .iter()
                    .any(|expected| expected.eq_ignore_ascii_case(&dev_path))
            })
            .cloned()
            .collect();
        if !matched_expected.is_empty() {
            physical = matched_expected;
            filtered_to_expected = true;
        } else if let Some(first_dev) = physical.first().map(|p| get_target_names(p).1) {
            // Expected monitor(s) are unavailable (e.g. unplugged); light up only one physical
            // monitor so we do not force Extend mode across unrelated panels.
            physical.retain(|p| get_target_names(p).1.eq_ignore_ascii_case(&first_dev));
        }
    }

    // If no virtual display is active and the target physical display set is already
    // active in QDC_ONLY_ACTIVE_PATHS (with no unexpected extra physical displays),
    // return immediately without calling SetDisplayConfig.
    if !active_paths.is_empty() && active_paths.iter().all(|p| !is_virtual_path(p)) {
        let active_target_paths: Vec<String> = active_paths
            .iter()
            .map(|p| get_target_names(p).1)
            .filter(|s| !s.trim().is_empty())
            .collect();
        let all_physical_active = physical.iter().all(|p| {
            let (_, dev_path) = get_target_names(p);
            active_target_paths
                .iter()
                .any(|active| active.eq_ignore_ascii_case(&dev_path))
        });
        let no_extra_physical = !filtered_to_expected
            || active_target_paths.iter().all(|active| {
                expected_paths
                    .iter()
                    .any(|expected| expected.eq_ignore_ascii_case(active))
            });
        if all_physical_active && no_extra_physical {
            return true;
        }
    }

    let (route, seen_targets) =
        select_unique_source_routes(physical, &active_paths, preferred_primary_path, |p| {
            get_target_names(p).1
        });

    if route.is_empty() {
        return false;
    }

    let verify_physical_only_active = || {
        read_topology(QDC_ONLY_ACTIVE_PATHS)
            .map(|(actual_paths, _)| {
                !actual_paths.is_empty()
                    && actual_paths.iter().any(is_known_physical_path)
                    && actual_paths.iter().all(|p| !is_virtual_path(p))
                    && (!filtered_to_expected
                        || actual_paths.iter().all(|p| {
                            let (_, dev_path) = get_target_names(p);
                            seen_targets
                                .iter()
                                .any(|target_path| target_path.eq_ignore_ascii_case(&dev_path))
                        }))
            })
            .unwrap_or(false)
    };

    let enforce_preferred_primary = || {
        if let Some(pref) = preferred_primary_path.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(win_name) = windows_name_for_monitor_path_impl(pref) {
                let _ = set_primary_by_windows_name_impl(&win_name);
            }
        }
    };

    // 1. Best path: if Windows' persistent CCD database (`QDC_DATABASE_CURRENT`) already
    //    represents a physical-only topology covering the available physical monitors,
    //    apply it directly via `SDC_USE_DATABASE_CURRENT | SDC_APPLY`. This restores the
    //    user's exact saved primary monitor, relative coordinates, resolutions, and timings
    //    without swapping GPU source IDs or synthesizing a fresh layout.
    if let Some((db_paths, _)) = read_topology(QDC_DATABASE_CURRENT) {
        let db_is_physical_only = !db_paths.is_empty()
            && db_paths.iter().any(is_known_physical_path)
            && db_paths.iter().all(|p| !is_virtual_path(p));
        let db_no_extra = !filtered_to_expected
            || db_paths.iter().all(|p| {
                let (_, dev_path) = get_target_names(p);
                seen_targets
                    .iter()
                    .any(|target_path| target_path.eq_ignore_ascii_case(&dev_path))
            });
        let db_covers_targets = db_is_physical_only
            && db_no_extra
            && seen_targets.iter().all(|target_path| {
                db_paths.iter().any(|p| {
                    let (_, dev_path) = get_target_names(p);
                    dev_path.eq_ignore_ascii_case(target_path)
                })
            });
        if db_covers_targets {
            let cur_val = unsafe {
                SetDisplayConfig(
                    0,
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                    SDC_USE_DATABASE_CURRENT | SDC_VALIDATE,
                )
            };
            if cur_val == 0 {
                let cur_app = unsafe {
                    SetDisplayConfig(
                        0,
                        std::ptr::null(),
                        0,
                        std::ptr::null(),
                        SDC_USE_DATABASE_CURRENT | SDC_APPLY,
                    )
                };
                if cur_app == 0 && verify_physical_only_active() {
                    enforce_preferred_primary();
                    return true;
                }
            }
        }
    }

    // 2. Next prefer Windows CCD database lookup for this exact physical monitor set:
    //    preserves the user's saved primary monitor, positions, resolutions, and DPI.
    let db_val = unsafe {
        SetDisplayConfig(
            route.len() as u32,
            route.as_ptr(),
            0,
            std::ptr::null(),
            SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_PATH_ORDER_CHANGES | SDC_VALIDATE,
        )
    };
    if db_val == 0 {
        let db_app = unsafe {
            SetDisplayConfig(
                route.len() as u32,
                route.as_ptr(),
                0,
                std::ptr::null(),
                SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_PATH_ORDER_CHANGES | SDC_APPLY,
            )
        };
        if db_app == 0 && verify_physical_only_active() {
            enforce_preferred_primary();
            return true;
        }
    }

    // 3. Fallback when Windows has no saved CCD database entry for this monitor set.
    let val = unsafe {
        SetDisplayConfig(
            route.len() as u32,
            route.as_ptr(),
            0,
            std::ptr::null(),
            SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VALIDATE | SDC_ALLOW_CHANGES,
        )
    };
    if val == 0 {
        let app = unsafe {
            SetDisplayConfig(
                route.len() as u32,
                route.as_ptr(),
                0,
                std::ptr::null(),
                SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_APPLY | SDC_ALLOW_CHANGES,
            )
        };
        if app == 0 && verify_physical_only_active() {
            enforce_preferred_primary();
            return true;
        }
    }
    false
}

/// Activates the MttVDD virtual display alongside available physical display(s)
/// (keeping physical primary monitor(s) ON and at `route[0]`).
pub fn activate_virtual_display_keeping_physical_impl() -> bool {
    activate_virtual_display_keeping_physical_with_primary_impl(None)
}

pub fn activate_virtual_display_keeping_physical_with_primary_impl(
    preferred_primary_path: Option<&str>,
) -> bool {
    let (active_paths, active_modes) = read_topology(QDC_ONLY_ACTIVE_PATHS)
        .unwrap_or_else(|| (Vec::new(), Vec::new()));
    let has_active_vdd = active_paths.iter().any(is_mttvdd_path);
    let has_active_physical = active_paths.iter().any(is_known_physical_path);
    if has_active_vdd && has_active_physical {
        return true;
    }
    let Some((all_paths, _)) = read_topology(QDC_ALL_PATHS) else {
        return false;
    };
    let Some(vdd_path) = all_paths
        .iter()
        .copied()
        .find(|p| p.target.target_available != 0 && is_mttvdd_path(p))
    else {
        return false;
    };

    let mut route: Vec<PathInfo> = Vec::new();
    let mut seen_targets: Vec<String> = Vec::new();
    let mut used_sources: Vec<(u32, i32, u32)> = Vec::new();

    let mut push_path = |mut p: PathInfo, preserve_modes: bool| {
        let (_, dev_path) = get_target_names(&p);
        if !dev_path.is_empty()
            && seen_targets
                .iter()
                .any(|t| t.eq_ignore_ascii_case(&dev_path))
        {
            return;
        }
        let src_key = (
            p.source.adapter_id.low_part,
            p.source.adapter_id.high_part,
            p.source.id,
        );
        if used_sources.contains(&src_key) {
            return;
        }
        if !dev_path.is_empty() {
            seen_targets.push(dev_path);
        }
        used_sources.push(src_key);
        p.flags |= DISPLAYCONFIG_PATH_ACTIVE;
        if !preserve_modes {
            p.source.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            p.target.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        }
        route.push(p);
    };

    // 1. Keep physical displays FIRST and preserve their exact active modeInfo (resolution,
    //    refresh rate, primary flag, and (x, y) left/right desktop position).
    let mut physical_candidates: Vec<PathInfo> = if has_active_physical {
        active_paths
            .iter()
            .copied()
            .filter(is_known_physical_path)
            .collect()
    } else {
        all_paths
            .iter()
            .copied()
            .filter(|p| p.target.target_available != 0 && is_known_physical_path(p))
            .collect()
    };
    let preserve_physical_modes = has_active_physical && !active_modes.is_empty();
    prioritize_primary_paths(&mut physical_candidates, preferred_primary_path, |p| {
        get_target_names(p).1
    });
    for p in physical_candidates {
        push_path(p, preserve_physical_modes);
    }
    // 2. Attach the MttVDD virtual path AFTER the physical display(s) with invalid mode
    //    indices so Windows assigns a default mode for the new virtual output only.
    push_path(vdd_path, false);

    if route.is_empty() {
        return false;
    }
    let modes_ptr = if preserve_physical_modes {
        active_modes.as_ptr()
    } else {
        std::ptr::null()
    };
    let modes_len = if preserve_physical_modes {
        active_modes.len() as u32
    } else {
        0
    };
    let val = unsafe {
        SetDisplayConfig(
            route.len() as u32,
            route.as_ptr(),
            modes_len,
            modes_ptr,
            SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VALIDATE | SDC_ALLOW_CHANGES,
        )
    };
    let (use_len, use_ptr) = if val == 0 {
        (modes_len, modes_ptr)
    } else {
        // Fallback: let Windows synthesize modes if supplied mode table was rejected.
        for p in &mut route {
            p.source.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            p.target.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        }
        let val_fallback = unsafe {
            SetDisplayConfig(
                route.len() as u32,
                route.as_ptr(),
                0,
                std::ptr::null(),
                SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VALIDATE | SDC_ALLOW_CHANGES,
            )
        };
        if val_fallback != 0 {
            return false;
        }
        (0, std::ptr::null())
    };
    let app = unsafe {
        SetDisplayConfig(
            route.len() as u32,
            route.as_ptr(),
            use_len,
            use_ptr,
            SDC_USE_SUPPLIED_DISPLAY_CONFIG
                | SDC_APPLY
                | SDC_NO_OPTIMIZATION
                | SDC_ALLOW_CHANGES,
        )
    };
    if app != 0 {
        return false;
    }
    for attempt in 0..20 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if read_topology(QDC_ONLY_ACTIVE_PATHS)
            .map(|(paths, _)| {
                paths.iter().any(is_mttvdd_path) && paths.iter().any(is_known_physical_path)
            })
            .unwrap_or(false)
        {
            return true;
        }
    }
    false
}

pub fn activate_physical_displays_keeping_virtual_impl() -> bool {
    activate_physical_displays_keeping_virtual_with_primary_impl(None)
}

pub fn activate_physical_displays_keeping_virtual_with_primary_impl(
    preferred_primary_path: Option<&str>,
) -> bool {
    let active_paths = read_topology(QDC_ONLY_ACTIVE_PATHS)
        .map(|(paths, _)| paths)
        .unwrap_or_default();
    let Some((all_paths, _)) = read_topology(QDC_ALL_PATHS) else {
        return false;
    };
    let physical: Vec<PathInfo> = all_paths
        .into_iter()
        .filter(|p| p.target.target_available != 0 && is_known_physical_path(p))
        .collect();
    if physical.is_empty() {
        return false;
    }

    // If every available physical display is already active, no topology change needed.
    let active_target_paths: Vec<String> = active_paths
        .iter()
        .map(|p| get_target_names(p).1)
        .filter(|s| !s.trim().is_empty())
        .collect();
    let all_physical_active = physical.iter().all(|p| {
        let (_, dev_path) = get_target_names(p);
        active_target_paths
            .iter()
            .any(|active| active.eq_ignore_ascii_case(&dev_path))
    });
    if all_physical_active && active_paths.iter().any(is_known_physical_path) {
        return true;
    }

    // Build a combined route: place physical display(s) FIRST (with preferred primary at
    // route[0]) so Windows does not promote the virtual display to primary (0,0), then keep
    // active virtual display(s) attached so DXGI capture never drops mid-switch.
    let mut route: Vec<PathInfo> = Vec::new();
    let mut seen_targets: Vec<String> = Vec::new();
    let mut used_sources: Vec<(u32, i32, u32)> = Vec::new();

    let mut push_path = |mut p: PathInfo| {
        let (_, dev_path) = get_target_names(&p);
        if !dev_path.is_empty()
            && seen_targets
                .iter()
                .any(|t| t.eq_ignore_ascii_case(&dev_path))
        {
            return;
        }
        let src_key = (
            p.source.adapter_id.low_part,
            p.source.adapter_id.high_part,
            p.source.id,
        );
        if used_sources.contains(&src_key) {
            return;
        }
        if !dev_path.is_empty() {
            seen_targets.push(dev_path);
        }
        used_sources.push(src_key);
        p.flags |= DISPLAYCONFIG_PATH_ACTIVE;
        p.source.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        p.target.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        route.push(p);
    };

    // 1. Place physical paths FIRST (active physical before inactive; preferred primary first).
    let mut physical_ordered: Vec<PathInfo> = active_paths
        .iter()
        .copied()
        .filter(is_known_physical_path)
        .chain(physical)
        .collect();
    prioritize_primary_paths(&mut physical_ordered, preferred_primary_path, |p| {
        get_target_names(p).1
    });
    for p in physical_ordered {
        push_path(p);
    }
    // 2. Keep currently active virtual paths attached LAST so DXGI capture never drops mid-switch.
    for p in active_paths.iter().copied().filter(is_virtual_path) {
        push_path(p);
    }

    if route.is_empty() {
        return false;
    }
    let val = unsafe {
        SetDisplayConfig(
            route.len() as u32,
            route.as_ptr(),
            0,
            std::ptr::null(),
            SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VALIDATE | SDC_ALLOW_CHANGES,
        )
    };
    if val == 0 {
        let app = unsafe {
            SetDisplayConfig(
                route.len() as u32,
                route.as_ptr(),
                0,
                std::ptr::null(),
                SDC_USE_SUPPLIED_DISPLAY_CONFIG
                    | SDC_APPLY
                    | SDC_NO_OPTIMIZATION
                    | SDC_ALLOW_CHANGES,
            )
        };
        if app == 0 {
            for attempt in 0..15 {
                if attempt > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                if let Some((actual_paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) {
                    if actual_paths.iter().any(is_known_physical_path) {
                        if let Some(pref) = preferred_primary_path
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            if let Some(win_name) = windows_name_for_monitor_path_impl(pref) {
                                let _ = set_primary_by_windows_name_impl(&win_name);
                            }
                        }
                        return true;
                    }
                }
            }
        }
    }
    // Fallback if combined virtual+physical topology was rejected by driver.
    restore_available_physical_displays_with_primary_impl(preferred_primary_path)
}

#[cfg(test)]
pub(super) fn make_test_mode(info_type: u32, x: i32, y: i32) -> ModeInfo {
    let mut m = ModeInfo {
        info_type,
        id: 0,
        adapter_id: Luid::default(),
        data: [0x1122_3344_5566_7788, 0x0000_0000_AABB_CCDD, 0xEEFF_0011_0000_0000, 0, 0, 0],
    };
    if info_type == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
        set_source_mode_position(&mut m, x, y);
    }
    m
}

#[cfg(test)]
pub(super) fn database_restore_flags() -> u32 {
    SDC_TOPOLOGY_SUPPLIED | SDC_ALLOW_PATH_ORDER_CHANGES
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_path(adapter_low: u32, source_id: u32, target_id: u32, active: bool) -> PathInfo {
        let adapter = Luid {
            low_part: adapter_low,
            high_part: 0,
        };
        PathInfo {
            source: PathSourceInfo {
                adapter_id: adapter,
                id: source_id,
                mode_info_idx: 0,
                status_flags: 0,
            },
            target: PathTargetInfo {
                adapter_id: adapter,
                id: target_id,
                mode_info_idx: 0,
                output_technology: 0,
                rotation: 0,
                scaling: 0,
                refresh_num: 60,
                refresh_den: 1,
                scan_line_ordering: 0,
                target_available: 1,
                status_flags: 0,
            },
            flags: if active { DISPLAYCONFIG_PATH_ACTIVE } else { 0 },
        }
    }

    #[test]
    fn select_unique_source_routes_prefers_active_bindings_and_keeps_primary_first() {
        // Monitor B (target 2) is currently active on source 0 and has only source 0 available.
        // Monitor A (target 1, preferred primary) is inactive and can use source 0 or source 1.
        // Monitor C (target 3) is inactive and can use source 1 or source 2.
        let active_paths = vec![make_path(1, 0, 2, true)];
        let candidates = vec![
            make_path(1, 0, 1, false),
            make_path(1, 1, 1, false),
            make_path(1, 0, 2, false), // active via active_paths match
            make_path(1, 1, 3, false),
            make_path(1, 2, 3, false),
        ];

        let (route, seen) =
            select_unique_source_routes(candidates, &active_paths, Some("mon-a"), |p| {
                match p.target.id {
                    1 => "mon-a".to_string(),
                    2 => "mon-b".to_string(),
                    3 => "mon-c".to_string(),
                    _ => String::new(),
                }
            });

        assert_eq!(route.len(), 3);
        assert_eq!(seen.len(), 3);
        // Preferred primary monitor A must be route[0] using source 1 (not stealing source 0).
        assert_eq!(route[0].target.id, 1);
        assert_eq!(route[0].source.id, 1);
        // Active monitor B retains its active source 0.
        let mon_b = route.iter().find(|p| p.target.id == 2).unwrap();
        assert_eq!(mon_b.source.id, 0);
        // Monitor C gets source 2.
        let mon_c = route.iter().find(|p| p.target.id == 3).unwrap();
        assert_eq!(mon_c.source.id, 2);
    }
}
