use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use piulink_linux_suite::deb::{package_deb, stage_deb_tree, PackageDebOptions};
use piulink_linux_suite::doctor::{collect_doctor_report, format_doctor_human, DoctorOptions};
use piulink_linux_suite::lifecycle::{
    install_user, setup_suite, uninstall_user, InstallUserOptions, SetupOptions,
    UninstallUserOptions,
};
use piulink_linux_suite::spec::{
    DebArch, HostMode, OPTIONAL_SUITE_BINARIES, REQUIRED_SUITE_BINARIES,
};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "piulink-suite-test-{label}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn make_fake_elf64(arch: DebArch) -> Vec<u8> {
    let mut bytes = vec![0u8; 64];
    bytes[0..6].copy_from_slice(b"\x7fELF\x02\x01");
    bytes[6] = 1; // EV_CURRENT
    let machine = arch.elf_machine().to_le_bytes();
    bytes[18] = machine[0];
    bytes[19] = machine[1];
    bytes
}

fn populate_fake_binaries(bin_dir: &Path, arch: DebArch, include_optional: bool) {
    fs::create_dir_all(bin_dir).expect("create bin dir");
    let payload = make_fake_elf64(arch);
    for name in REQUIRED_SUITE_BINARIES {
        fs::write(bin_dir.join(name), &payload).expect("write required bin");
    }
    if include_optional {
        for name in OPTIONAL_SUITE_BINARIES {
            fs::write(bin_dir.join(name), &payload).expect("write optional bin");
        }
    }
}

#[test]
fn install_setup_doctor_and_uninstall_lifecycle() {
    let tmp = TempDir::new("lifecycle");
    let bin_dir = tmp.path().join("bins");
    let home_dir = tmp.path().join("home");
    let icon_src = tmp.path().join("icon.png");
    fs::write(&icon_src, b"\x89PNG\r\n\x1a\nfake").expect("write icon");
    populate_fake_binaries(&bin_dir, DebArch::Amd64, true);

    // 1. Install into isolated user home
    let install_res = install_user(&InstallUserOptions {
        bin_dir: bin_dir.clone(),
        home_dir: Some(home_dir.clone()),
        icon_path: Some(icon_src),
        dry_run: false,
        skip_systemctl: true,
        json: false,
    })
    .expect("install_user should succeed");

    assert_eq!(install_res.installed_binaries.len(), 6);
    assert!(home_dir.join(".local/bin/piulink-linux-client").is_file());
    assert!(home_dir.join(".local/bin/piulink-linux-player").is_file());
    assert!(home_dir.join(".local/bin/piulink-linux-host").is_file());
    assert!(home_dir.join(".local/bin/piulink-stream-host").is_file());
    assert!(home_dir.join(".local/bin/piulink-suite").is_file());
    assert!(home_dir.join(".local/bin/piulink-linux").is_file());

    let desktop = fs::read_to_string(home_dir.join(".local/share/applications/piulink.desktop"))
        .expect("desktop entry");
    assert!(desktop.contains("Name=PiuLink"));
    assert!(desktop.contains("piulink-linux-client"));

    let unit = fs::read_to_string(home_dir.join(".config/systemd/user/piulink-host.service"))
        .expect("systemd unit");
    assert!(unit.contains("ExecStart=%h/.local/bin/piulink-linux-host run"));

    // 2. Doctor reports all 4 core components healthy
    let report = collect_doctor_report(
        &DoctorOptions {
            bin_dir: Some(home_dir.join(".local/bin")),
            home_dir: Some(home_dir.clone()),
            json: true,
        },
        "0.2.0",
    );
    assert!(report.pure_rust);
    assert!(report.healthy);
    assert_eq!(report.components.len(), 4);
    assert!(report.components.iter().all(|c| c.found && c.executable));
    let human = format_doctor_human(&report);
    assert!(human.contains("READY"));
    assert!(human.contains("piulink-linux-client"));
    assert!(human.contains("piulink-stream-host"));

    // 3. Setup writes suite.json for headless mode without invoking external host binary
    let setup_res = setup_suite(
        &SetupOptions {
            mode: HostMode::Headless,
            home_dir: Some(home_dir.clone()),
            bin_dir: Some(home_dir.join(".local/bin")),
            enable_service: false,
            skip_host_cmd: true,
            skip_systemctl: true,
            json: false,
        },
        "0.2.0",
    )
    .expect("setup_suite should succeed");
    assert_eq!(setup_res.mode, "headless");
    let cfg = fs::read_to_string(&setup_res.config_path).expect("read suite.json");
    assert!(cfg.contains("\"mode\": \"headless\""));
    assert!(cfg.contains("\"pureRust\": true"));

    // 4. Uninstall preserves config by default
    let uninst = uninstall_user(&UninstallUserOptions {
        home_dir: Some(home_dir.clone()),
        purge_config: false,
        dry_run: false,
        skip_systemctl: true,
        json: false,
    })
    .expect("uninstall_user should succeed");
    assert!(uninst.config_preserved);
    assert!(!home_dir.join(".local/bin/piulink-linux-client").exists());
    assert!(!home_dir
        .join(".config/systemd/user/piulink-host.service")
        .exists());
    assert!(home_dir.join(".config/piulink/suite.json").is_file());

    // 5. Uninstall with --purge-config removes config dir
    let uninst_purge = uninstall_user(&UninstallUserOptions {
        home_dir: Some(home_dir.clone()),
        purge_config: true,
        dry_run: false,
        skip_systemctl: true,
        json: false,
    })
    .expect("uninstall_user --purge-config should succeed");
    assert!(!uninst_purge.config_preserved);
    assert!(!home_dir.join(".config/piulink").exists());
}

#[test]
fn deb_staging_layout_and_pure_rust_archive() {
    let tmp = TempDir::new("deb-stage");
    let bin_dir = tmp.path().join("bins");
    let stage_dir = tmp.path().join("stage");
    let out_dir = tmp.path().join("out");
    let icon_src = tmp.path().join("piulink.png");
    fs::write(&icon_src, b"\x89PNG\r\n\x1a\nicon").expect("write icon");
    populate_fake_binaries(&bin_dir, DebArch::Amd64, true);

    let opts = PackageDebOptions {
        bin_dir: bin_dir.clone(),
        out_dir: out_dir.clone(),
        version: Some("0.2.0".to_string()),
        arch: DebArch::Amd64,
        licenses_dir: None,
        icon_path: Some(icon_src),
        readme_path: None,
        skip_elf_check: false,
        pure_rust_ar: true,
        json: false,
    };

    let staged = stage_deb_tree(&opts, &stage_dir).expect("stage_deb_tree should succeed");
    assert_eq!(staged.version, "0.2.0");
    assert_eq!(staged.binaries.len(), 6);

    // Verify all pure-Rust binaries and single desktop/systemd layout
    for bin in REQUIRED_SUITE_BINARIES {
        assert!(stage_dir.join("usr/bin").join(bin).is_file());
    }
    assert!(stage_dir.join("usr/share/applications/piulink.desktop").is_file());
    assert!(!stage_dir
        .join("usr/share/applications/piulink-suite-setup.desktop")
        .exists());
    assert!(stage_dir
        .join("usr/lib/systemd/user/piulink-host.service")
        .is_file());
    assert!(stage_dir
        .join("usr/share/icons/hicolor/512x512/apps/piulink.png")
        .is_file());
    assert_eq!(
        fs::read_to_string(stage_dir.join("usr/share/piulink-suite/version")).unwrap(),
        "0.2.0\n"
    );

    let control = fs::read_to_string(stage_dir.join("DEBIAN/control")).expect("read control");
    assert!(control.contains("Package: piulink-suite"));
    assert!(control.contains("Version: 0.2.0"));
    assert!(control.contains("Architecture: amd64"));
    assert!(control.contains("Depends: libc6\n"));
    assert!(control.contains("Recommends: "));
    assert!(control.contains("pulseaudio-utils"));
    assert!(control.contains("Provides: piulink-client, piulink-host"));
    assert!(control.contains("\n Single integrated pure-Rust package"));
    assert!(control.contains("\n streaming player, host supervisor"));
    assert!(control.contains("\n Zero .NET, Qt, Sunshine"));
    // Verify Debian control syntax: every non-empty line is either "Field: value" or starts with ' '
    for line in control.lines() {
        if !line.is_empty() && !line.starts_with(' ') {
            assert!(line.contains(':'), "invalid Debian control line: {line:?}");
        }
    }
    assert!(!control.contains("qml6-module"));
    assert!(!control.contains("sunshine"));
    assert!(!control.contains("libicu"));

    let md5sums = fs::read_to_string(stage_dir.join("DEBIAN/md5sums")).expect("read md5sums");
    assert!(md5sums.contains("usr/bin/piulink-linux-client"));
    assert!(md5sums.contains("usr/bin/piulink-stream-host"));
    assert!(md5sums.contains("usr/share/applications/piulink.desktop"));
    assert!(!md5sums.contains("DEBIAN/"));

    // Build pure-Rust .deb archive and validate ar container structure
    let result = package_deb(&opts).expect("package_deb should succeed");
    assert_eq!(result.builder, "pure-rust-ar");
    let deb_path = PathBuf::from(&result.output_path);
    assert!(deb_path.ends_with("piulink-suite_0.2.0_amd64.deb"));
    let raw = fs::read(&deb_path).expect("read .deb");
    assert!(raw.starts_with(b"!<arch>\n"));
    let raw_str = String::from_utf8_lossy(&raw);
    assert!(raw_str.contains("debian-binary"));
    assert!(raw_str.contains("2.0\n"));
    assert!(raw_str.contains("control.tar"));
    assert!(raw_str.contains("data.tar"));
    assert!(raw_str.contains("./usr/bin/piulink-linux-client"));
    assert!(raw_str.contains("./usr/share/applications/piulink.desktop"));
}

#[test]
fn rejects_legacy_non_rust_artifacts_and_wrong_elf_arch() {
    let tmp = TempDir::new("reject");
    let bin_dir = tmp.path().join("bins");
    let out_dir = tmp.path().join("out");
    populate_fake_binaries(&bin_dir, DebArch::Arm64, false);

    // Wrong arch (arm64 binaries for amd64 deb) must fail ELF verification
    let wrong_arch = package_deb(&PackageDebOptions {
        bin_dir: bin_dir.clone(),
        out_dir: out_dir.clone(),
        version: Some("0.2.0".to_string()),
        arch: DebArch::Amd64,
        licenses_dir: None,
        icon_path: None,
        readme_path: None,
        skip_elf_check: false,
        pure_rust_ar: true,
        json: false,
    });
    assert!(wrong_arch.is_err());
    assert!(wrong_arch.unwrap_err().contains("e_machine=183"));

    // Legacy artifact in bin_dir must be rejected
    fs::write(bin_dir.join("libpiulink-x11-input.so"), b"legacy").expect("write legacy");
    let legacy_err = package_deb(&PackageDebOptions {
        bin_dir: bin_dir.clone(),
        out_dir,
        version: Some("0.2.0".to_string()),
        arch: DebArch::Arm64,
        licenses_dir: None,
        icon_path: None,
        readme_path: None,
        skip_elf_check: false,
        pure_rust_ar: true,
        json: false,
    });
    assert!(legacy_err.is_err());
    assert!(legacy_err.unwrap_err().contains("legacy non-Rust artifact"));
}
