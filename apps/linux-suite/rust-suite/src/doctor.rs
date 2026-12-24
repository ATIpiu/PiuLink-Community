use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

use crate::spec::{
    CORE_COMPONENTS, DESKTOP_ENTRY_NAME, FORBIDDEN_LEGACY_ARTIFACTS, SYSTEMD_UNIT_NAME,
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComponentStatus {
    pub name: String,
    pub found: bool,
    pub path: Option<String>,
    pub executable: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatus {
    pub unit_name: String,
    pub unit_file: Option<String>,
    pub enabled: String,
    pub active: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayEnvironment {
    pub session_type: Option<String>,
    pub wayland_display: Option<String>,
    pub x11_display: Option<String>,
    pub xauthority: Option<String>,
    pub wayland_ready: bool,
    pub x11_ready: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubsystemCheck {
    pub name: String,
    pub ready: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorReport {
    pub suite_version: String,
    pub pure_rust: bool,
    pub overall_status: String,
    pub healthy: bool,
    pub installed: bool,
    pub client_ready: bool,
    pub host_ready: bool,
    pub components: Vec<ComponentStatus>,
    pub suite_binary: ComponentStatus,
    pub desktop_entry: Option<String>,
    pub systemd_service: ServiceStatus,
    pub display: DisplayEnvironment,
    pub subsystems: Vec<SubsystemCheck>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct DoctorProbe {
    pub components: Vec<ComponentStatus>,
    pub suite_binary: ComponentStatus,
    pub desktop_entry: Option<String>,
    pub systemd_service: ServiceStatus,
    pub display: DisplayEnvironment,
    pub subsystems: Vec<SubsystemCheck>,
    pub legacy_artifacts: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DoctorOptions {
    pub bin_dir: Option<PathBuf>,
    pub home_dir: Option<PathBuf>,
    pub json: bool,
    pub strict: bool,
}

pub fn resolve_home_dir(override_home: Option<&Path>) -> PathBuf {
    if let Some(dir) = override_home {
        return dir.to_path_buf();
    }
    if let Ok(home) = env::var("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home);
        }
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        if !profile.is_empty() {
            return PathBuf::from(profile);
        }
    }
    PathBuf::from(".")
}

fn build_binary_search_dirs(
    extra_bin_dir: Option<&Path>,
    exe_dir: Option<&Path>,
    home_dir: &Path,
) -> Vec<PathBuf> {
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = extra_bin_dir {
        search_dirs.push(dir.to_path_buf());
    }
    if let Some(parent) = exe_dir {
        search_dirs.push(parent.to_path_buf());
    }
    search_dirs.push(PathBuf::from("/usr/bin"));
    search_dirs.push(PathBuf::from("/usr/local/bin"));
    search_dirs.push(home_dir.join(".local/bin"));
    if let Some(path_var) = env::var_os("PATH") {
        for p in env::split_paths(&path_var) {
            search_dirs.push(p);
        }
    }
    search_dirs
}

fn find_binary_in_dirs(name: &str, search_dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in search_dirs {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            let exe_candidate = dir.join(format!("{name}.exe"));
            if exe_candidate.is_file() {
                return Some(exe_candidate);
            }
        }
    }
    None
}

pub fn find_binary(name: &str, extra_bin_dir: Option<&Path>, home_dir: &Path) -> Option<PathBuf> {
    let exe_dir = env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let search_dirs = build_binary_search_dirs(extra_bin_dir, exe_dir.as_deref(), home_dir);
    find_binary_in_dirs(name, &search_dirs)
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

fn inspect_component(name: &str, bin_dir: Option<&Path>, home_dir: &Path) -> ComponentStatus {
    match find_binary(name, bin_dir, home_dir) {
        Some(path) => {
            let executable = is_executable(&path);
            ComponentStatus {
                name: name.to_string(),
                found: true,
                path: Some(path.display().to_string()),
                executable,
            }
        }
        None => ComponentStatus {
            name: name.to_string(),
            found: false,
            path: None,
            executable: false,
        },
    }
}

fn find_shared_library(candidates: &[&str]) -> Option<PathBuf> {
    let lib_dirs = [
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
        "/usr/lib64",
        "/usr/lib",
    ];
    for dir in lib_dirs {
        let base = Path::new(dir);
        if !base.is_dir() {
            continue;
        }
        for name in candidates {
            let path = base.join(name);
            if path.exists() {
                return Some(path);
            }
        }
    }
    None
}

fn query_systemctl_user(verb: &str) -> String {
    match Command::new("systemctl")
        .args(["--user", verb, SYSTEMD_UNIT_NAME])
        .output()
    {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if !stdout.is_empty() {
                stdout
            } else if !stderr.is_empty() {
                stderr
            } else if out.status.success() {
                "ok".to_string()
            } else {
                "unknown".to_string()
            }
        }
        Err(_) => "unavailable".to_string(),
    }
}

fn find_unit_file(home_dir: &Path) -> Option<PathBuf> {
    let candidates = [
        home_dir
            .join(".config/systemd/user")
            .join(SYSTEMD_UNIT_NAME),
        PathBuf::from("/usr/lib/systemd/user").join(SYSTEMD_UNIT_NAME),
        PathBuf::from("/etc/systemd/user").join(SYSTEMD_UNIT_NAME),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

fn find_desktop_entry(home_dir: &Path) -> Option<PathBuf> {
    let candidates = [
        home_dir
            .join(".local/share/applications")
            .join(DESKTOP_ENTRY_NAME),
        PathBuf::from("/usr/share/applications").join(DESKTOP_ENTRY_NAME),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

fn find_dri_render_node() -> Option<PathBuf> {
    let mut nodes: Vec<PathBuf> = std::fs::read_dir("/dev/dri")
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .map(|name| name.starts_with("renderD"))
                .unwrap_or(false)
        })
        .collect();
    nodes.sort();
    nodes.into_iter().next()
}

pub fn collect_doctor_report(opts: &DoctorOptions, suite_version: &str) -> DoctorReport {
    let home_dir = resolve_home_dir(opts.home_dir.as_deref());
    let components: Vec<ComponentStatus> = CORE_COMPONENTS
        .iter()
        .map(|name| inspect_component(name, opts.bin_dir.as_deref(), &home_dir))
        .collect();
    let suite_binary = inspect_component("piulink-suite", opts.bin_dir.as_deref(), &home_dir);

    let unit_file = find_unit_file(&home_dir).map(|p| p.display().to_string());
    let systemd_service = ServiceStatus {
        unit_name: SYSTEMD_UNIT_NAME.to_string(),
        unit_file,
        enabled: query_systemctl_user("is-enabled"),
        active: query_systemctl_user("is-active"),
    };

    let session_type = env::var("XDG_SESSION_TYPE").ok().filter(|s| !s.is_empty());
    let wayland_display = env::var("WAYLAND_DISPLAY").ok().filter(|s| !s.is_empty());
    let x11_display = env::var("DISPLAY").ok().filter(|s| !s.is_empty());
    let xauthority = env::var("XAUTHORITY").ok().filter(|s| !s.is_empty());

    let wayland_lib = find_shared_library(&["libwayland-client.so.0"]);
    let x11_lib = find_shared_library(&["libX11.so.6"]);
    let xtst_lib = find_shared_library(&["libXtst.so.6"]);
    let pipewire_lib = find_shared_library(&["libpipewire-0.3.so.0"]);
    let pulse_lib = find_shared_library(&["libpulse-simple.so.0", "libpulse.so.0"]);
    let va_lib = find_shared_library(&["libva.so.2"]);
    let dri_render = find_dri_render_node();
    let gtk_lib = find_shared_library(&["libgtk-3.so.0"]);
    let webkit_lib = find_shared_library(&["libwebkit2gtk-4.1.so.0", "libwebkit2gtk-4.0.so.37"]);
    let avcodec_lib = find_shared_library(&[
        "libavcodec.so.62",
        "libavcodec.so.61",
        "libavcodec.so.60",
        "libavcodec.so.59",
    ]);

    let display = DisplayEnvironment {
        session_type,
        // Player currently renders via X11/XWayland; do not report Wayland ready without a Wayland session and XWayland.
        wayland_ready: wayland_display.is_some()
            && wayland_lib.is_some()
            && x11_display.is_some()
            && x11_lib.is_some(),
        x11_ready: x11_display.is_some() && x11_lib.is_some(),
        wayland_display,
        x11_display,
        xauthority,
    };

    let subsystems = vec![
        SubsystemCheck {
            name: "wayland".to_string(),
            ready: wayland_lib.is_some(),
            detail: wayland_lib
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "libwayland-client.so.0 not found".to_string()),
        },
        SubsystemCheck {
            name: "x11".to_string(),
            ready: x11_lib.is_some() && xtst_lib.is_some(),
            detail: match (x11_lib, xtst_lib) {
                (Some(x11), Some(xtst)) => format!("{}, {}", x11.display(), xtst.display()),
                (Some(x11), None) => format!("{} (missing libXtst.so.6)", x11.display()),
                _ => "libX11.so.6 not found".to_string(),
            },
        },
        SubsystemCheck {
            name: "pipewire-audio".to_string(),
            ready: pipewire_lib.is_some() || pulse_lib.is_some(),
            detail: match (pipewire_lib, pulse_lib) {
                (Some(pw), Some(pa)) => format!("{}, {}", pw.display(), pa.display()),
                (Some(pw), None) => pw.display().to_string(),
                (None, Some(pa)) => pa.display().to_string(),
                (None, None) => "PipeWire/PulseAudio runtime libraries not found".to_string(),
            },
        },
        SubsystemCheck {
            name: "va-api".to_string(),
            ready: va_lib.is_some() && dri_render.is_some(),
            detail: match (va_lib, dri_render) {
                (Some(va), Some(node)) => format!("{} + {}", va.display(), node.display()),
                (Some(va), None) => format!("{} (no /dev/dri/renderD*)", va.display()),
                (None, Some(node)) => format!("{} present, libva.so.2 not found", node.display()),
                (None, None) => "libva.so.2 and /dev/dri/renderD* not found".to_string(),
            },
        },
        SubsystemCheck {
            name: "gtk-webkit-gui".to_string(),
            ready: gtk_lib.is_some() && webkit_lib.is_some(),
            detail: match (gtk_lib, webkit_lib) {
                (Some(gtk), Some(wk)) => format!("{}, {}", gtk.display(), wk.display()),
                (Some(gtk), None) => format!("{} (missing libwebkit2gtk-4.1.so.0)", gtk.display()),
                _ => "GTK3/WebKit2GTK runtime libraries not found".to_string(),
            },
        },
        SubsystemCheck {
            name: "ffmpeg-decode".to_string(),
            ready: avcodec_lib.is_some(),
            detail: avcodec_lib
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "libavcodec.so.* not found".to_string()),
        },
    ];

    let mut legacy_artifacts = Vec::new();
    for legacy in FORBIDDEN_LEGACY_ARTIFACTS {
        if let Some(path) = find_binary(legacy, opts.bin_dir.as_deref(), &home_dir) {
            legacy_artifacts.push(path.display().to_string());
        }
    }

    let mut report = evaluate_doctor_report(
        suite_version,
        DoctorProbe {
            components,
            suite_binary,
            desktop_entry: find_desktop_entry(&home_dir).map(|p| p.display().to_string()),
            systemd_service,
            display,
            subsystems,
            legacy_artifacts,
        },
    );
    let user_local_bin = home_dir.join(".local/bin");
    for comp in &report.components {
        if let Some(ref resolved) = comp.path {
            let resolved_path = Path::new(resolved);
            let local_shadow = user_local_bin.join(&comp.name);
            if local_shadow.is_file() && resolved_path.parent() != Some(user_local_bin.as_path()) {
                report.warnings.push(format!(
                    "duplicate user-local binary in {} shadows or duplicates {}: {}",
                    user_local_bin.display(),
                    resolved,
                    local_shadow.display()
                ));
            }
        }
    }
    report
}

pub fn evaluate_doctor_report(suite_version: &str, probe: DoctorProbe) -> DoctorReport {
    let DoctorProbe {
        components,
        suite_binary,
        desktop_entry,
        systemd_service,
        display,
        subsystems,
        legacy_artifacts,
    } = probe;

    let mut warnings = Vec::new();
    for comp in &components {
        if !comp.found {
            warnings.push(format!("missing component binary: {}", comp.name));
        } else if !comp.executable {
            warnings.push(format!("component is not executable: {}", comp.name));
        }
    }
    if systemd_service.unit_file.is_none() {
        warnings.push(format!(
            "systemd user unit '{SYSTEMD_UNIT_NAME}' is not installed yet"
        ));
    } else if systemd_service.active == "failed" {
        warnings.push(format!(
            "systemd user unit '{SYSTEMD_UNIT_NAME}' is in failed state"
        ));
    } else if systemd_service.active != "active" {
        warnings.push(format!(
            "systemd user unit '{SYSTEMD_UNIT_NAME}' is not active (active={})",
            systemd_service.active
        ));
    }

    let subsystem_ready = |name: &str| {
        subsystems
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.ready)
            .unwrap_or(false)
    };
    let gui_ready = subsystem_ready("gtk-webkit-gui");
    let decode_ready = subsystem_ready("ffmpeg-decode");
    let display_ready = display.x11_ready || display.wayland_ready;

    if !gui_ready {
        warnings.push(
            "GUI runtime libraries missing (gtk-webkit-gui); client UI cannot start".to_string(),
        );
    }
    if !decode_ready {
        warnings.push(
            "FFmpeg decode runtime libraries missing (ffmpeg-decode); player cannot decode"
                .to_string(),
        );
    }
    if !display_ready {
        warnings.push("no usable X11/XWayland display environment detected for client".to_string());
    }

    for path in legacy_artifacts {
        warnings.push(format!("legacy non-Rust artifact detected on system: {path}"));
    }

    let component_ok = |name: &str| {
        components
            .iter()
            .find(|c| c.name == name)
            .map(|c| c.found && c.executable)
            .unwrap_or(false)
    };
    let all_components_ok = components.iter().all(|c| c.found && c.executable);
    let installed = all_components_ok && systemd_service.unit_file.is_some();
    let client_ready = component_ok("piulink-linux-client")
        && component_ok("piulink-linux-player")
        && gui_ready
        && decode_ready
        && display_ready;
    let host_ready = component_ok("piulink-linux-host")
        && component_ok("piulink-stream-host")
        && systemd_service.unit_file.is_some()
        && systemd_service.active == "active";

    let service_failed = systemd_service.active == "failed";
    let healthy = installed && client_ready && host_ready && !service_failed;
    let overall_status = if !installed {
        "INCOMPLETE"
    } else if healthy {
        "READY"
    } else {
        "DEGRADED"
    }
    .to_string();

    DoctorReport {
        suite_version: suite_version.to_string(),
        pure_rust: true,
        overall_status,
        healthy,
        installed,
        client_ready,
        host_ready,
        components,
        suite_binary,
        desktop_entry,
        systemd_service,
        display,
        subsystems,
        warnings,
    }
}

pub fn doctor_exit_result(report: &DoctorReport, strict: bool) -> Result<(), String> {
    if !report.installed {
        return Err(format!(
            "doctor check failed: installation incomplete (status={})",
            report.overall_status
        ));
    }
    if report.systemd_service.active == "failed" {
        return Err(format!(
            "doctor check failed: systemd service '{}' is in failed state (status={})",
            report.systemd_service.unit_name, report.overall_status
        ));
    }
    if strict && !report.healthy {
        return Err(format!(
            "doctor strict check failed (status={}, clientReady={}, hostReady={})",
            report.overall_status, report.client_ready, report.host_ready
        ));
    }
    Ok(())
}

pub fn format_doctor_human(report: &DoctorReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "PiuLink Linux Integrated Suite v{} (Pure Rust)\n",
        report.suite_version
    ));
    out.push_str(&format!("Overall Status: {}\n", report.overall_status));
    out.push_str("Readiness:\n");
    out.push_str(&format!(
        "  Installation  : {}\n",
        if report.installed { "OK" } else { "INCOMPLETE" }
    ));
    out.push_str(&format!(
        "  Client GUI    : {}\n",
        if report.client_ready {
            "READY"
        } else {
            "NOT READY"
        }
    ));
    let host_label = if report.systemd_service.unit_file.is_none() {
        "NOT INSTALLED"
    } else if report.systemd_service.active == "failed" {
        "FAILED"
    } else if report.host_ready {
        "READY"
    } else {
        "NOT ACTIVE"
    };
    out.push_str(&format!("  Host Service  : {host_label}\n\n"));

    out.push_str("Components:\n");
    for c in &report.components {
        let status = if c.found && c.executable {
            "OK"
        } else if c.found {
            "NOT-EXEC"
        } else {
            "MISSING"
        };
        let path = c.path.as_deref().unwrap_or("-");
        out.push_str(&format!("  [{status:8}] {:22} {path}\n", c.name));
    }
    let suite_status = if report.suite_binary.found {
        "OK"
    } else {
        "MISSING"
    };
    out.push_str(&format!(
        "  [{suite_status:8}] {:22} {}\n",
        report.suite_binary.name,
        report.suite_binary.path.as_deref().unwrap_or("-")
    ));

    out.push_str("\nDesktop & Service:\n");
    out.push_str(&format!(
        "  Desktop Entry : {}\n",
        report.desktop_entry.as_deref().unwrap_or("not installed")
    ));
    out.push_str(&format!(
        "  Systemd Unit  : {} (enabled={}, active={})\n",
        report
            .systemd_service
            .unit_file
            .as_deref()
            .unwrap_or("not installed"),
        report.systemd_service.enabled,
        report.systemd_service.active
    ));

    out.push_str("\nDisplay & Runtime Subsystems:\n");
    out.push_str(&format!(
        "  Session       : type={} wayland={} display={}\n",
        report.display.session_type.as_deref().unwrap_or("-"),
        report.display.wayland_display.as_deref().unwrap_or("-"),
        report.display.x11_display.as_deref().unwrap_or("-")
    ));
    for sub in &report.subsystems {
        let tag = if sub.ready { "OK" } else { "MISS" };
        out.push_str(&format!("  [{tag:4}] {:16} {}\n", sub.name, sub.detail));
    }

    if !report.warnings.is_empty() {
        out.push_str("\nWarnings:\n");
        for w in &report.warnings {
            out.push_str(&format!("  - {w}\n"));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_binary_prefers_exe_dir_over_user_local_bin() {
        let root = std::env::temp_dir().join(format!("piulink_doctor_order_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe_dir = root.join("usr_bin");
        let home_dir = root.join("home");
        let local_bin = home_dir.join(".local/bin");
        std::fs::create_dir_all(&exe_dir).unwrap();
        std::fs::create_dir_all(&local_bin).unwrap();

        let sys_bin = exe_dir.join("piulink-linux-host");
        let user_bin = local_bin.join("piulink-linux-host");
        std::fs::write(&sys_bin, b"sys").unwrap();
        std::fs::write(&user_bin, b"user").unwrap();

        let dirs = build_binary_search_dirs(None, Some(&exe_dir), &home_dir);
        assert_eq!(find_binary_in_dirs("piulink-linux-host", &dirs), Some(sys_bin));

        let override_dirs = build_binary_search_dirs(Some(&local_bin), Some(&exe_dir), &home_dir);
        assert_eq!(
            find_binary_in_dirs("piulink-linux-host", &override_dirs),
            Some(user_bin)
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
