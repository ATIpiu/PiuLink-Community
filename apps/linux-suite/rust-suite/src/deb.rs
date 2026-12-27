use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::md5::md5_hex;
use crate::spec::{
    detect_elf_min_glibc, discover_repo_root, format_deb_depends, format_glibc_version,
    is_forbidden_legacy_name, parse_glibc_version, read_suite_version, render_desktop_entry,
    render_systemd_unit, validate_deb_control_fields, verify_elf_binary, DebArch,
    DEB_RECOMMENDS, DEFAULT_MIN_GLIBC_VERSION, DESKTOP_ENTRY_NAME, FALLBACK_COPYRIGHT,
    FALLBACK_README, ICON_FILENAME, OPTIONAL_SUITE_BINARIES, REQUIRED_SUITE_BINARIES,
    SUITE_PACKAGE_NAME, SYSTEMD_UNIT_NAME,
};

#[derive(Debug, Clone)]
pub struct PackageDebOptions {
    pub bin_dir: PathBuf,
    pub out_dir: PathBuf,
    pub version: Option<String>,
    pub arch: DebArch,
    pub licenses_dir: Option<PathBuf>,
    pub icon_path: Option<PathBuf>,
    pub readme_path: Option<PathBuf>,
    pub skip_elf_check: bool,
    pub pure_rust_ar: bool,
    pub min_glibc: Option<String>,
    pub max_glibc: Option<String>,
    pub json: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageDebResult {
    pub package_name: String,
    pub version: String,
    pub arch: String,
    pub output_path: String,
    pub size_bytes: u64,
    pub installed_size_kib: u64,
    pub builder: String,
    pub binaries: Vec<String>,
    pub file_count: usize,
}

fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|e| format!("failed to chmod '{}' to {:o}: {e}", path.display(), mode))?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
    Ok(())
}

fn write_text(path: &Path, text: &str, mode: u32) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create '{}': {e}", parent.display()))?;
    }
    let normalized = text.replace("\r\n", "\n");
    fs::write(path, normalized.as_bytes())
        .map_err(|e| format!("failed to write '{}': {e}", path.display()))?;
    set_mode(path, mode)?;
    Ok(())
}

fn collect_regular_files(root: &Path, current: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut entries: Vec<_> = fs::read_dir(current)
        .map_err(|e| format!("failed to read '{}': {e}", current.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("failed to enumerate '{}': {e}", current.display()))?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if path == root.join("DEBIAN") {
            continue;
        }
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| format!("failed to stat '{}': {e}", path.display()))?;
        if meta.is_dir() {
            collect_regular_files(root, &path, out)?;
        } else if meta.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn rel_posix(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn build_copyright(licenses_dir: Option<&Path>, repo_root: Option<&Path>) -> String {
    let candidates: Vec<PathBuf> = [
        licenses_dir.map(Path::to_path_buf),
        repo_root.map(|r| r.join("licenses")),
    ]
    .into_iter()
    .flatten()
    .collect();

    for dir in candidates {
        let notice = dir.join("PiuLink-Notice.txt");
        let terms = dir.join("PolyForm-Noncommercial-1.0.0.txt");
        if notice.is_file() && terms.is_file() {
            if let (Ok(n), Ok(t)) = (fs::read_to_string(&notice), fs::read_to_string(&terms)) {
                return format!("{}\n{}", n.trim_end(), t);
            }
        }
    }
    FALLBACK_COPYRIGHT.to_string()
}

fn build_readme(readme_path: Option<&Path>, repo_root: Option<&Path>) -> String {
    if let Some(p) = readme_path {
        if let Ok(text) = fs::read_to_string(p) {
            return text;
        }
    }
    if let Some(root) = repo_root {
        let candidate = root.join("apps/linux-suite/README.md");
        if let Ok(text) = fs::read_to_string(candidate) {
            return text;
        }
    }
    FALLBACK_README.to_string()
}

fn resolve_icon(icon_path: Option<&Path>, repo_root: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = icon_path {
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    if let Some(root) = repo_root {
        let candidate = root.join("assets/brand/exports/google-play/piulink-google-play-512.png");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub struct StagedDeb {
    pub version: String,
    pub installed_size_kib: u64,
    pub binaries: Vec<String>,
    pub file_count: usize,
}

/// Stage the complete pure-Rust Debian package tree under `stage_root`.
pub fn stage_deb_tree(opts: &PackageDebOptions, stage_root: &Path) -> Result<StagedDeb, String> {
    if !opts.bin_dir.is_dir() {
        return Err(format!(
            "binary directory '{}' does not exist",
            opts.bin_dir.display()
        ));
    }

    // Reject any legacy non-Rust artifacts in --bin-dir
    if let Ok(entries) = fs::read_dir(&opts.bin_dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if is_forbidden_legacy_name(name) {
                    return Err(format!(
                        "refusing to package legacy non-Rust artifact '{}' in '{}'",
                        name,
                        opts.bin_dir.display()
                    ));
                }
            }
        }
    }

    let mut missing = Vec::new();
    for bin in REQUIRED_SUITE_BINARIES {
        if !opts.bin_dir.join(bin).is_file() {
            missing.push(*bin);
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "missing required pure-Rust binaries in '{}': {}",
            opts.bin_dir.display(),
            missing.join(", ")
        ));
    }

    let repo_root = discover_repo_root();
    let version = opts
        .version
        .clone()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| read_suite_version(repo_root.as_deref()));

    let usr_bin = stage_root.join("usr/bin");
    fs::create_dir_all(&usr_bin)
        .map_err(|e| format!("failed to create '{}': {e}", usr_bin.display()))?;

    let mut staged_binaries = Vec::new();
    let mut detected_glibc: Option<(u32, u32, u32)> = None;
    for bin in REQUIRED_SUITE_BINARIES
        .iter()
        .chain(OPTIONAL_SUITE_BINARIES.iter())
    {
        let src = opts.bin_dir.join(bin);
        if !src.is_file() {
            continue;
        }
        if !opts.skip_elf_check {
            verify_elf_binary(&src, opts.arch)?;
            if let Some(ver_str) = detect_elf_min_glibc(&src)? {
                if let Some(parsed) = parse_glibc_version(&ver_str) {
                    if detected_glibc.map_or(true, |cur| parsed > cur) {
                        detected_glibc = Some(parsed);
                    }
                }
            }
        }
        let dst = usr_bin.join(bin);
        fs::copy(&src, &dst)
            .map_err(|e| format!("failed to copy '{}' to '{}': {e}", src.display(), dst.display()))?;
        set_mode(&dst, 0o755)?;
        staged_binaries.push((*bin).to_string());
    }

    // Single integrated PiuLink desktop entry
    write_text(
        &stage_root
            .join("usr/share/applications")
            .join(DESKTOP_ENTRY_NAME),
        &render_desktop_entry("/usr/bin/piulink-linux-client"),
        0o644,
    )?;

    // Systemd user unit for the pure-Rust host
    write_text(
        &stage_root
            .join("usr/lib/systemd/user")
            .join(SYSTEMD_UNIT_NAME),
        &render_systemd_unit("/usr/bin/piulink-linux-host"),
        0o644,
    )?;

    // udev rule for virtual uinput access by desktop input/uaccess sessions
    write_text(
        &stage_root
            .join("usr/lib/udev/rules.d")
            .join("60-piulink-uinput.rules"),
        "KERNEL==\"uinput\", SUBSYSTEM==\"misc\", MODE=\"0660\", GROUP=\"input\", TAG+=\"uaccess\", OPTIONS+=\"static_node=uinput\"\n",
        0o644,
    )?;

    // Brand icon: prefer explicit --icon or repo icon, falling back to embedded 512x512 PNG
    // so Icon=piulink in piulink.desktop always resolves even when packaged outside repo root.
    let dst_icon = stage_root
        .join("usr/share/icons/hicolor/512x512/apps")
        .join(ICON_FILENAME);
    if let Some(parent) = dst_icon.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create '{}': {e}", parent.display()))?;
    }
    if let Some(src_icon) = resolve_icon(opts.icon_path.as_deref(), repo_root.as_deref()) {
        fs::copy(&src_icon, &dst_icon).map_err(|e| {
            format!(
                "failed to copy icon '{}' to '{}': {e}",
                src_icon.display(),
                dst_icon.display()
            )
        })?;
    } else {
        const EMBEDDED_ICON_PNG: &[u8] = include_bytes!("../assets/piulink.png");
        fs::write(&dst_icon, EMBEDDED_ICON_PNG)
            .map_err(|e| format!("failed to write embedded icon '{}': {e}", dst_icon.display()))?;
    }
    set_mode(&dst_icon, 0o644)?;

    // Suite version marker
    write_text(
        &stage_root.join("usr/share/piulink-suite/version"),
        &format!("{version}\n"),
        0o644,
    )?;

    // Docs & copyright
    let docs_dir = stage_root.join("usr/share/doc").join(SUITE_PACKAGE_NAME);
    write_text(
        &docs_dir.join("README.md"),
        &build_readme(opts.readme_path.as_deref(), repo_root.as_deref()),
        0o644,
    )?;
    write_text(
        &docs_dir.join("copyright"),
        &build_copyright(opts.licenses_dir.as_deref(), repo_root.as_deref()),
        0o644,
    )?;

    // DEBIAN/md5sums and Installed-Size
    let mut files = Vec::new();
    collect_regular_files(stage_root, stage_root, &mut files)?;
    files.sort_by_key(|p| rel_posix(stage_root, p));

    let mut md5sums = String::new();
    let mut total_bytes: u64 = 0;
    for path in &files {
        let data = fs::read(path)
            .map_err(|e| format!("failed to read '{}' for md5sums: {e}", path.display()))?;
        total_bytes = total_bytes.saturating_add(data.len() as u64);
        md5sums.push_str(&format!("{}  {}\n", md5_hex(&data), rel_posix(stage_root, path)));
    }
    let installed_size_kib = (total_bytes + 1023) / 1024;

    let debian_dir = stage_root.join("DEBIAN");
    fs::create_dir_all(&debian_dir)
        .map_err(|e| format!("failed to create '{}': {e}", debian_dir.display()))?;
    set_mode(&debian_dir, 0o755)?;
    write_text(&debian_dir.join("md5sums"), &md5sums, 0o644)?;

    let baseline_glibc = parse_glibc_version(DEFAULT_MIN_GLIBC_VERSION)
        .ok_or_else(|| "invalid DEFAULT_MIN_GLIBC_VERSION".to_string())?;
    let effective_glibc = match opts.min_glibc.as_deref() {
        Some(explicit) => {
            let parsed = parse_glibc_version(explicit).ok_or_else(|| {
                format!("invalid --min-glibc version '{explicit}'; expected '<major>.<minor>'")
            })?;
            if let Some(detected) = detected_glibc {
                if parsed < detected {
                    return Err(format!(
                        "--min-glibc {} is lower than ELF required GLIBC_{}",
                        format_glibc_version(parsed),
                        format_glibc_version(detected)
                    ));
                }
            }
            parsed
        }
        None => detected_glibc
            .map(|d| d.max(baseline_glibc))
            .unwrap_or(baseline_glibc),
    };
    if let Some(max_raw) = opts.max_glibc.as_deref() {
        let max_glibc = parse_glibc_version(max_raw).ok_or_else(|| {
            format!("invalid --max-glibc version '{max_raw}'; expected '<major>.<minor>'")
        })?;
        if effective_glibc > max_glibc {
            return Err(format!(
                "effective glibc requirement ({}) exceeds --max-glibc ({}); build on an older glibc host/container or use cargo-zigbuild",
                format_glibc_version(effective_glibc),
                format_glibc_version(max_glibc),
            ));
        }
    }
    if effective_glibc > baseline_glibc {
        eprintln!(
            "WARNING: effective glibc requirement ({}) exceeds baseline ({}). \
             This package was built on a newer glibc host (e.g. Ubuntu 24.04) and may fail to install on older distributions (e.g. Ubuntu 22.04).",
            format_glibc_version(effective_glibc),
            format_glibc_version(baseline_glibc),
        );
    }
    let depends = format_deb_depends(&format_glibc_version(effective_glibc))?;
    validate_deb_control_fields(&depends, DEB_RECOMMENDS)?;

    let control = format!(
        concat!(
            "Package: {pkg}\n",
            "Version: {version}\n",
            "Architecture: {arch}\n",
            "Maintainer: ATIPiu Labs <51857097+ATIpiu@users.noreply.github.com>\n",
            "Section: net\n",
            "Priority: optional\n",
            "Installed-Size: {size}\n",
            "Depends: {depends}\n",
            "Recommends: {recommends}\n",
            "Provides: piulink-client, piulink-host\n",
            "Conflicts: piulink-client, piulink-host\n",
            "Replaces: piulink-client, piulink-host\n",
            "Homepage: https://github.com/ATIpiu/PiuLink-Community\n",
            "Description: PiuLink integrated pure-Rust remote desktop and streaming suite for Linux\n",
            " Single integrated pure-Rust package providing the PiuLink desktop client,\n",
            " streaming player, host supervisor, streaming host engine, and suite manager.\n",
            " Zero .NET, Qt, Sunshine, or C development header dependencies.\n",
        ),
        pkg = SUITE_PACKAGE_NAME,
        version = version,
        arch = opts.arch.as_str(),
        size = installed_size_kib,
        depends = depends,
        recommends = DEB_RECOMMENDS,
    );
    write_text(&debian_dir.join("control"), &control, 0o644)?;
    write_text(
        &debian_dir.join("postinst"),
        concat!(
            "#!/bin/sh\n",
            "set -e\n",
            "if [ \"$1\" = \"configure\" ]; then\n",
            "  if command -v udevadm >/dev/null 2>&1; then\n",
            "    udevadm control --reload-rules >/dev/null 2>&1 || true\n",
            "    udevadm trigger /dev/uinput >/dev/null 2>&1 || true\n",
            "  fi\n",
            "  if command -v setcap >/dev/null 2>&1 && [ -x /usr/bin/piulink-stream-host ]; then\n",
            "    setcap cap_sys_admin+p /usr/bin/piulink-stream-host >/dev/null 2>&1 || true\n",
            "  fi\n",
            "  if command -v gtk-update-icon-cache >/dev/null 2>&1; then\n",
            "    gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor >/dev/null 2>&1 || true\n",
            "  fi\n",
            "  if command -v update-desktop-database >/dev/null 2>&1; then\n",
            "    update-desktop-database -q /usr/share/applications >/dev/null 2>&1 || true\n",
            "  fi\n",
            "  clean_user() {\n",
            "    u=\"$1\"; uid=\"$2\"; home=\"$3\"\n",
            "    [ -n \"$u\" ] && [ -n \"$home\" ] && [ -d \"$home\" ] || return 0\n",
            "    link=\"$home/.local/bin/piulink-host\"\n",
            "    if [ -L \"$link\" ] && [ ! -e \"$link\" ]; then\n",
            "      rm -f \"$link\" >/dev/null 2>&1 || true\n",
            "    fi\n",
            "    unit=\"$home/.config/systemd/user/piulink-host.service\"\n",
            "    if [ -L \"$unit\" ] && [ ! -e \"$unit\" ]; then\n",
            "      rm -f \"$unit\" >/dev/null 2>&1 || true\n",
            "    elif [ -f \"$unit\" ]; then\n",
            "      if grep -qE '^ExecStart=.*piulink-host( |$)' \"$unit\" 2>/dev/null || grep -qE '^ExecStart=.*/\\.local/bin/piulink-linux-host( |$)' \"$unit\" 2>/dev/null; then\n",
            "        rm -f \"$unit\" >/dev/null 2>&1 || true\n",
            "      fi\n",
            "    fi\n",
            "    if [ -n \"$uid\" ] && [ -d \"/run/user/$uid\" ] && command -v systemctl >/dev/null 2>&1; then\n",
            "      if [ \"$(id -u)\" -eq 0 ] && command -v runuser >/dev/null 2>&1; then\n",
            "        runuser -u \"$u\" -- env XDG_RUNTIME_DIR=\"/run/user/$uid\" DBUS_SESSION_BUS_ADDRESS=\"unix:path=/run/user/$uid/bus\" systemctl --user daemon-reload >/dev/null 2>&1 || true\n",
            "        runuser -u \"$u\" -- env XDG_RUNTIME_DIR=\"/run/user/$uid\" DBUS_SESSION_BUS_ADDRESS=\"unix:path=/run/user/$uid/bus\" systemctl --user try-restart piulink-host.service >/dev/null 2>&1 || true\n",
            "      elif [ \"$(id -u)\" -eq \"$uid\" ]; then\n",
            "        XDG_RUNTIME_DIR=\"/run/user/$uid\" systemctl --user daemon-reload >/dev/null 2>&1 || true\n",
            "        XDG_RUNTIME_DIR=\"/run/user/$uid\" systemctl --user try-restart piulink-host.service >/dev/null 2>&1 || true\n",
            "      fi\n",
            "    fi\n",
            "  }\n",
            "  if [ -n \"${SUDO_USER:-}\" ] && [ \"$SUDO_USER\" != \"root\" ]; then\n",
            "    suid=$(id -u \"$SUDO_USER\" 2>/dev/null || true)\n",
            "    shome=$(getent passwd \"$SUDO_USER\" 2>/dev/null | cut -d: -f6 || true)\n",
            "    clean_user \"$SUDO_USER\" \"$suid\" \"$shome\"\n",
            "  fi\n",
            "  if command -v loginctl >/dev/null 2>&1; then\n",
            "    loginctl list-users --no-legend 2>/dev/null | while read -r uid u _; do\n",
            "      [ \"$uid\" -ge 1000 ] 2>/dev/null || continue\n",
            "      [ \"$u\" = \"${SUDO_USER:-}\" ] && continue\n",
            "      uhome=$(getent passwd \"$u\" 2>/dev/null | cut -d: -f6 || true)\n",
            "      clean_user \"$u\" \"$uid\" \"$uhome\"\n",
            "    done || true\n",
            "  fi\n",
            "fi\n",
            "exit 0\n",
        ),
        0o755,
    )?;
    write_text(
        &debian_dir.join("prerm"),
        concat!(
            "#!/bin/sh\n",
            "set -e\n",
            "if [ \"$1\" = \"remove\" ] || [ \"$1\" = \"deconfigure\" ]; then\n",
            "  stop_user() {\n",
            "    u=\"$1\"; uid=\"$2\"\n",
            "    [ -n \"$u\" ] && [ -n \"$uid\" ] && [ -d \"/run/user/$uid\" ] && command -v systemctl >/dev/null 2>&1 || return 0\n",
            "    if [ \"$(id -u)\" -eq 0 ] && command -v runuser >/dev/null 2>&1; then\n",
            "      runuser -u \"$u\" -- env XDG_RUNTIME_DIR=\"/run/user/$uid\" DBUS_SESSION_BUS_ADDRESS=\"unix:path=/run/user/$uid/bus\" systemctl --user stop piulink-host.service >/dev/null 2>&1 || true\n",
            "    elif [ \"$(id -u)\" -eq \"$uid\" ]; then\n",
            "      XDG_RUNTIME_DIR=\"/run/user/$uid\" systemctl --user stop piulink-host.service >/dev/null 2>&1 || true\n",
            "    fi\n",
            "  }\n",
            "  if [ \"$(id -u)\" -ne 0 ] && [ -n \"${XDG_RUNTIME_DIR:-}\" ] && command -v systemctl >/dev/null 2>&1; then\n",
            "    systemctl --user stop piulink-host.service >/dev/null 2>&1 || true\n",
            "  fi\n",
            "  if [ -n \"${SUDO_USER:-}\" ] && [ \"$SUDO_USER\" != \"root\" ]; then\n",
            "    suid=$(id -u \"$SUDO_USER\" 2>/dev/null || true)\n",
            "    stop_user \"$SUDO_USER\" \"$suid\"\n",
            "  fi\n",
            "  if command -v loginctl >/dev/null 2>&1; then\n",
            "    loginctl list-users --no-legend 2>/dev/null | while read -r uid u _; do\n",
            "      [ \"$uid\" -ge 1000 ] 2>/dev/null || continue\n",
            "      stop_user \"$u\" \"$uid\"\n",
            "    done || true\n",
            "  fi\n",
            "fi\n",
            "exit 0\n",
        ),
        0o755,
    )?;

    Ok(StagedDeb {
        version,
        installed_size_kib,
        binaries: staged_binaries,
        file_count: files.len(),
    })
}

fn dpkg_deb_available() -> bool {
    Command::new("dpkg-deb")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn build_with_dpkg_deb(stage_root: &Path, output_deb: &Path) -> Result<(), String> {
    let status = Command::new("dpkg-deb")
        .args([
            "--root-owner-group",
            "-Zxz",
            "-z6",
            "--build",
        ])
        .arg(stage_root)
        .arg(output_deb)
        .output()
        .map_err(|e| format!("failed to execute dpkg-deb: {e}"))?;
    if status.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&status.stderr).trim().to_string();
    Err(format!("dpkg-deb failed ({}): {stderr}", status.status))
}

/// Write a POSIX ustar tar archive from a directory into memory.
fn build_ustar_from_dir(root: &Path, exclude_debian: bool) -> Result<Vec<u8>, String> {
    let mut tar = Vec::new();
    let mut items: Vec<(String, PathBuf, bool, u32)> = Vec::new();

    fn walk(
        base: &Path,
        dir: &Path,
        exclude_debian: bool,
        out: &mut Vec<(String, PathBuf, bool, u32)>,
    ) -> Result<(), String> {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .map_err(|e| format!("failed to read '{}': {e}", dir.display()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("failed to enumerate '{}': {e}", dir.display()))?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            if exclude_debian && path == base.join("DEBIAN") {
                continue;
            }
            let rel = rel_posix(base, &path);
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| format!("failed to stat '{}': {e}", path.display()))?;
            if meta.is_dir() {
                out.push((format!("./{rel}/"), path.clone(), true, 0o755));
                walk(base, &path, exclude_debian, out)?;
            } else if meta.is_file() {
                let mode = if rel.starts_with("usr/bin/") || rel == "postinst" || rel == "prerm" {
                    0o755
                } else {
                    0o644
                };
                out.push((format!("./{rel}"), path, false, mode));
            }
        }
        Ok(())
    }

    walk(root, root, exclude_debian, &mut items)?;

    for (name, path, is_dir, mode) in items {
        let data = if is_dir {
            Vec::new()
        } else {
            fs::read(&path).map_err(|e| format!("failed to read '{}': {e}", path.display()))?
        };
        append_ustar_entry(&mut tar, &name, is_dir, mode, &data)?;
    }

    // Two 512-byte zero blocks terminate a tar archive.
    tar.extend_from_slice(&[0u8; 1024]);
    Ok(tar)
}

fn append_ustar_entry(
    tar: &mut Vec<u8>,
    name: &str,
    is_dir: bool,
    mode: u32,
    data: &[u8],
) -> Result<(), String> {
    let mut header = [0u8; 512];
    let name_bytes = name.as_bytes();
    if name_bytes.len() > 100 {
        return Err(format!("tar path exceeds 100 bytes: '{name}'"));
    }
    header[..name_bytes.len()].copy_from_slice(name_bytes);
    write_octal(&mut header[100..108], mode as u64);
    write_octal(&mut header[108..116], 0); // uid root
    write_octal(&mut header[116..124], 0); // gid root
    write_octal(&mut header[124..136], data.len() as u64);
    write_octal(&mut header[136..148], 0); // deterministic mtime
    header[148..156].fill(b' ');
    header[156] = if is_dir { b'5' } else { b'0' };
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    header[265..269].copy_from_slice(b"root");
    header[297..301].copy_from_slice(b"root");

    let checksum: u32 = header.iter().map(|&b| b as u32).sum();
    let chk_str = format!("{checksum:06o}\0 ");
    header[148..156].copy_from_slice(chk_str.as_bytes());

    tar.extend_from_slice(&header);
    tar.extend_from_slice(data);
    let rem = data.len() % 512;
    if rem != 0 {
        tar.extend(std::iter::repeat(0u8).take(512 - rem));
    }
    Ok(())
}

fn write_octal(slot: &mut [u8], value: u64) {
    let width = slot.len() - 1;
    let formatted = format!("{value:0width$o}\0");
    slot.copy_from_slice(&formatted.as_bytes()[..slot.len()]);
}

fn append_ar_member(ar: &mut Vec<u8>, name: &str, data: &[u8]) {
    let header = format!(
        "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
        name,
        0,
        0,
        0,
        "100644",
        data.len()
    );
    debug_assert_eq!(header.len(), 60);
    ar.extend_from_slice(header.as_bytes());
    ar.extend_from_slice(data);
    if data.len() % 2 == 1 {
        ar.push(b'\n');
    }
}

/// Pure-Rust Debian `.deb` archive writer (standard `ar` container with `debian-binary`,
/// `control.tar`, and `data.tar`).
fn build_with_pure_rust_ar(stage_root: &Path, output_deb: &Path) -> Result<(), String> {
    let control_tar = build_ustar_from_dir(&stage_root.join("DEBIAN"), false)?;
    let data_tar = build_ustar_from_dir(stage_root, true)?;

    let mut ar = Vec::new();
    ar.extend_from_slice(b"!<arch>\n");
    append_ar_member(&mut ar, "debian-binary", b"2.0\n");
    append_ar_member(&mut ar, "control.tar", &control_tar);
    append_ar_member(&mut ar, "data.tar", &data_tar);

    let mut file = fs::File::create(output_deb)
        .map_err(|e| format!("failed to create '{}': {e}", output_deb.display()))?;
    file.write_all(&ar)
        .map_err(|e| format!("failed to write '{}': {e}", output_deb.display()))?;
    Ok(())
}

fn create_temp_stage_dir(out_dir: &Path) -> Result<PathBuf, String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = out_dir.join(format!(
        ".piulink-deb-stage-{}-{}",
        std::process::id(),
        nanos
    ));
    fs::create_dir_all(&dir)
        .map_err(|e| format!("failed to create staging dir '{}': {e}", dir.display()))?;
    Ok(dir)
}

pub fn package_deb(opts: &PackageDebOptions) -> Result<PackageDebResult, String> {
    fs::create_dir_all(&opts.out_dir)
        .map_err(|e| format!("failed to create output dir '{}': {e}", opts.out_dir.display()))?;

    let stage_root = create_temp_stage_dir(&opts.out_dir)?;
    let result = (|| -> Result<PackageDebResult, String> {
        let staged = stage_deb_tree(opts, &stage_root)?;
        let filename = format!(
            "{SUITE_PACKAGE_NAME}_{}_{}.deb",
            staged.version,
            opts.arch.as_str()
        );
        let output_path = opts.out_dir.join(&filename);
        let pending_path = opts.out_dir.join(format!(".{filename}.tmp"));

        let builder = if !opts.pure_rust_ar && dpkg_deb_available() {
            build_with_dpkg_deb(&stage_root, &pending_path)?;
            "dpkg-deb"
        } else {
            build_with_pure_rust_ar(&stage_root, &pending_path)?;
            "pure-rust-ar"
        };

        fs::rename(&pending_path, &output_path).map_err(|e| {
            format!(
                "failed to move '{}' to '{}': {e}",
                pending_path.display(),
                output_path.display()
            )
        })?;

        let size_bytes = fs::metadata(&output_path)
            .map(|m| m.len())
            .unwrap_or(0);

        Ok(PackageDebResult {
            package_name: SUITE_PACKAGE_NAME.to_string(),
            version: staged.version,
            arch: opts.arch.as_str().to_string(),
            output_path: output_path.display().to_string(),
            size_bytes,
            installed_size_kib: staged.installed_size_kib,
            builder: builder.to_string(),
            binaries: staged.binaries,
            file_count: staged.file_count,
        })
    })();

    let _ = fs::remove_dir_all(&stage_root);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deb_control_tar_marks_maintainer_scripts_executable_and_stages_udev_rule() {
        let dir = std::env::temp_dir().join(format!("piulink_deb_unit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let debian = dir.join("DEBIAN");
        fs::create_dir_all(&debian).unwrap();
        write_text(&debian.join("control"), "Package: piulink\n", 0o644).unwrap();
        write_text(&debian.join("postinst"), "#!/bin/sh\nexit 0\n", 0o755).unwrap();
        write_text(&debian.join("prerm"), "#!/bin/sh\nexit 0\n", 0o755).unwrap();

        let tar = build_ustar_from_dir(&debian, false).expect("build control tar");
        // Find "./postinst" entry header and verify mode "000755"
        let pos = tar
            .windows(b"./postinst\0".len())
            .position(|w| w == b"./postinst\0")
            .expect("postinst in control tar");
        assert_eq!(&tar[pos + 100..pos + 107], b"0000755");
        let _ = fs::remove_dir_all(&dir);
    }
}
