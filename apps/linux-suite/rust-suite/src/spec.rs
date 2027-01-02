use std::path::{Path, PathBuf};

pub const SUITE_PACKAGE_NAME: &str = "piulink-suite";
pub const DEFAULT_SUITE_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SYSTEMD_UNIT_NAME: &str = "piulink-host.service";
pub const DESKTOP_ENTRY_NAME: &str = "piulink.desktop";
pub const ICON_NAME: &str = "piulink";
pub const ICON_FILENAME: &str = "piulink.png";

/// Core 5 pure-Rust runtime components checked by `status` and `doctor`.
pub const CORE_COMPONENTS: &[&str] = &[
    "piulink-linux-client",
    "piulink-linux-player",
    "piulink-linux-host",
    "piulink-stream-host",
    "piulink-direct",
];

/// All 6 required binaries in the integrated pure-Rust Linux suite package.
pub const REQUIRED_SUITE_BINARIES: &[&str] = &[
    "piulink-linux-client",
    "piulink-linux-player",
    "piulink-linux-host",
    "piulink-stream-host",
    "piulink-direct",
    "piulink-suite",
];

/// Optional companion binaries bundled when present in `--bin-dir`.
pub const OPTIONAL_SUITE_BINARIES: &[&str] = &["piulink-linux"];

/// Legacy non-Rust artifacts that MUST NOT appear in a pure-Rust suite payload.
pub const FORBIDDEN_LEGACY_ARTIFACTS: &[&str] = &[
    "sunshine",
    "PiuLink-Stream",
    "libpiulink-x11-input.so",
    "PiuLink.Linux",
    "PiuLink.Host.Linux",
    "piulink-suite-setup",
    "piulink-host-setup-user",
    "bootstrap-ubuntu-26.04-x64.sh",
];

pub const DEFAULT_MIN_GLIBC_VERSION: &str = "2.31";
pub const DEB_DEPENDS: &str = "libc6 (>= 2.31)";
pub const DEB_RECOMMENDS: &str = "libgtk-3-0t64 | libgtk-3-0, libwebkit2gtk-4.1-0, libavcodec62 | libavcodec61 | libavcodec60 | libavcodec-extra, gstreamer1.0-tools, gstreamer1.0-pipewire, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, libpipewire-0.3-0t64 | libpipewire-0.3-0, libpulse0, pulseaudio-utils, libx11-6, libxtst6, libva2, fonts-noto-cjk | fonts-wqy-microhei";
pub const REQUIRED_DEB_RECOMMENDS: &[&str] = &["pulseaudio-utils"];

pub const FALLBACK_COPYRIGHT: &str = "\
PiuLink Integrated Suite for Linux (Pure Rust)\n\
Copyright (c) ATIPiu Labs\n\
Licensed under the PolyForm Noncommercial License 1.0.0.\n\
See https://github.com/ATIpiu/PiuLink-Community for full license notices.\n";

pub const FALLBACK_README: &str = "\
# PiuLink Linux Integrated Suite\n\n\
Single pure-Rust integrated package for Linux (client, player, host, stream engine, and suite manager).\n\
Run `piulink-suite doctor` to inspect runtime readiness or `piulink-suite setup desktop` to configure the host service.\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostMode {
    Desktop,
    Niri,
    Headless,
}

impl HostMode {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "desktop" => Ok(Self::Desktop),
            "niri" => Ok(Self::Niri),
            "headless" => Ok(Self::Headless),
            other => Err(format!(
                "unsupported setup mode '{other}'; expected 'desktop', 'niri', or 'headless'"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Niri => "niri",
            Self::Headless => "headless",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebArch {
    Amd64,
    Arm64,
}

impl DebArch {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "amd64" | "x86_64" | "x64" => Ok(Self::Amd64),
            "arm64" | "aarch64" => Ok(Self::Arm64),
            other => Err(format!(
                "unsupported architecture '{other}'; expected 'amd64' or 'arm64'"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Amd64 => "amd64",
            Self::Arm64 => "arm64",
        }
    }

    pub fn elf_machine(self) -> u16 {
        match self {
            Self::Amd64 => 62,  // EM_X86_64
            Self::Arm64 => 183, // EM_AARCH64
        }
    }
}

pub fn render_desktop_entry(client_exec: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=PiuLink\n\
         Name[zh_CN]=PiuLink\n\
         Comment=PiuLink integrated remote desktop and streaming suite\n\
         Comment[zh_CN]=PiuLink 跨平台远程桌面与串流整合端\n\
         Exec={client_exec}\n\
         Icon={ICON_NAME}\n\
         Terminal=false\n\
         Categories=Network;RemoteAccess;\n\
         StartupWMClass=piulink-linux-client\n"
    )
}

pub fn render_systemd_unit(host_exec: &str) -> String {
    format!(
        "[Unit]\n\
         Description=PiuLink Host for Linux\n\
         PartOf=graphical-session.target\n\
         After=graphical-session.target pipewire-pulse.service\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStartPre=-{host_exec} repair-desktop\n\
         ExecStart={host_exec} run\n\
         KillMode=control-group\n\
         Restart=on-failure\n\
         RestartSec=3\n\
         TimeoutStopSec=15\n\
         UMask=0077\n\
         \n\
         [Install]\n\
         WantedBy=graphical-session.target\n"
    )
}

pub fn read_suite_version(repo_root: Option<&Path>) -> String {
    if let Some(root) = repo_root {
        let version_file = root.join("apps/linux-suite/VERSION");
        if let Ok(text) = std::fs::read_to_string(version_file) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    DEFAULT_SUITE_VERSION.to_string()
}

#[test]
fn installed_suite_reports_package_version_without_a_checkout() {
    assert_eq!(read_suite_version(None), env!("CARGO_PKG_VERSION"));
}

pub fn discover_repo_root() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.to_path_buf());
        }
    }
    for start in candidates {
        let mut dir = start.as_path();
        loop {
            if dir.join("apps/linux-suite/VERSION").is_file() {
                return Some(dir.to_path_buf());
            }
            match dir.parent() {
                Some(parent) => dir = parent,
                None => break,
            }
        }
    }
    None
}

pub fn verify_elf_binary(path: &Path, arch: DebArch) -> Result<(), String> {
    let data = std::fs::read(path)
        .map_err(|e| format!("failed to read '{}' for ELF check: {e}", path.display()))?;
    if data.len() < 20 {
        return Err(format!(
            "'{}' is too small to be a valid ELF64 binary ({} bytes)",
            path.display(),
            data.len()
        ));
    }
    // ELF magic + 64-bit (2) + little-endian (1)
    if &data[0..6] != b"\x7fELF\x02\x01" {
        return Err(format!(
            "'{}' is not a 64-bit little-endian Linux ELF binary",
            path.display()
        ));
    }
    let e_machine = u16::from_le_bytes([data[18], data[19]]);
    if e_machine != arch.elf_machine() {
        return Err(format!(
            "'{}' has ELF e_machine={} but expected {} for {}",
            path.display(),
            e_machine,
            arch.elf_machine(),
            arch.as_str()
        ));
    }
    Ok(())
}

pub fn is_forbidden_legacy_name(name: &str) -> bool {
    if FORBIDDEN_LEGACY_ARTIFACTS.contains(&name) {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".dll")
        || lower.ends_with(".appimage")
        || lower.starts_with("libpiulink-x11-input")
}

pub fn parse_glibc_version(raw: &str) -> Option<(u32, u32, u32)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = trimmed.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    let patch = match parts.next() {
        Some(p) => p.parse::<u32>().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub fn format_glibc_version((major, minor, patch): (u32, u32, u32)) -> String {
    if patch == 0 {
        format!("{major}.{minor}")
    } else {
        format!("{major}.{minor}.{patch}")
    }
}

/// Scan an ELF binary for `GLIBC_<major>.<minor>[.<patch>]` symbol version tags and
/// return the highest required GLIBC version, if any.
pub fn detect_elf_min_glibc(path: &Path) -> Result<Option<String>, String> {
    let data = std::fs::read(path)
        .map_err(|e| format!("failed to read '{}' for GLIBC scan: {e}", path.display()))?;
    let needle = b"GLIBC_";
    let mut max_ver: Option<(u32, u32, u32)> = None;
    let mut i = 0;
    while i + needle.len() < data.len() {
        if &data[i..i + needle.len()] == needle {
            let start = i + needle.len();
            let mut end = start;
            while end < data.len() && (data[end].is_ascii_digit() || data[end] == b'.') {
                end += 1;
            }
            // Require a clean token boundary (NUL or non-alphanumeric/underscore)
            let bounded = end > start
                && (end == data.len()
                    || (!data[end].is_ascii_alphanumeric() && data[end] != b'_'));
            if bounded {
                if let Ok(ver_str) = std::str::from_utf8(&data[start..end]) {
                    if let Some(parsed) = parse_glibc_version(ver_str) {
                        if max_ver.map_or(true, |cur| parsed > cur) {
                            max_ver = Some(parsed);
                        }
                    }
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
    Ok(max_ver.map(format_glibc_version))
}

pub fn format_deb_depends(min_glibc: &str) -> Result<String, String> {
    let parsed = parse_glibc_version(min_glibc).ok_or_else(|| {
        format!("invalid minimum glibc version '{min_glibc}'; expected '<major>.<minor>'")
    })?;
    Ok(format!("libc6 (>= {})", format_glibc_version(parsed)))
}

pub fn validate_deb_control_fields(depends: &str, recommends: &str) -> Result<(), String> {
    let has_versioned_libc = depends.split(',').any(|entry| {
        let trimmed = entry.trim();
        let Some(rest) = trimmed.strip_prefix("libc6") else {
            return false;
        };
        let rest = rest.trim();
        let Some(inner) = rest.strip_prefix("(>=").and_then(|s| s.strip_suffix(')')) else {
            return false;
        };
        parse_glibc_version(inner).is_some()
    });
    if !has_versioned_libc {
        return Err(format!(
            "Debian Depends must specify a minimum libc6 version constraint (e.g. 'libc6 (>= 2.31)'), got '{depends}'"
        ));
    }

    let rec_tokens: Vec<&str> = recommends
        .split(',')
        .flat_map(|group| group.split('|'))
        .map(|item| item.trim().split_whitespace().next().unwrap_or(""))
        .collect();
    for required in REQUIRED_DEB_RECOMMENDS {
        if !rec_tokens.contains(required) {
            return Err(format!(
                "Debian Recommends is missing required runtime package '{required}'"
            ));
        }
    }
    Ok(())
}
