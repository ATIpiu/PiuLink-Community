use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use piulink_linux_suite::deb::{package_deb, stage_deb_tree, PackageDebOptions};
use piulink_linux_suite::doctor::{
    collect_doctor_report, doctor_exit_result, evaluate_doctor_report, format_doctor_human,
    ComponentStatus, DisplayEnvironment, DoctorOptions, DoctorProbe, ServiceStatus, SubsystemCheck,
};
use piulink_linux_suite::lifecycle::{
    install_user, setup_suite, uninstall_user, InstallUserOptions, SetupOptions,
    UninstallUserOptions,
};
use piulink_linux_suite::spec::{
    validate_deb_control_fields, DebArch, HostMode, CORE_COMPONENTS, DEB_DEPENDS, DEB_RECOMMENDS,
    OPTIONAL_SUITE_BINARIES, REQUIRED_SUITE_BINARIES, SYSTEMD_UNIT_NAME,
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

    assert_eq!(install_res.installed_binaries.len(), 7);
    assert!(home_dir.join(".local/bin/piulink-linux-client").is_file());
    assert!(home_dir.join(".local/bin/piulink-linux-player").is_file());
    assert!(home_dir.join(".local/bin/piulink-linux-host").is_file());
    assert!(home_dir.join(".local/bin/piulink-stream-host").is_file());
    assert!(home_dir.join(".local/bin/piulink-direct").is_file());
    assert!(home_dir.join(".local/bin/piulink-suite").is_file());
    assert!(home_dir.join(".local/bin/piulink-linux").is_file());

    let desktop = fs::read_to_string(home_dir.join(".local/share/applications/piulink.desktop"))
        .expect("desktop entry");
    assert!(desktop.contains("Name=PiuLink"));
    assert!(desktop.contains("piulink-linux-client"));

    let unit = fs::read_to_string(home_dir.join(".config/systemd/user/piulink-host.service"))
        .expect("systemd unit");
    assert!(unit.contains("ExecStart=%h/.local/bin/piulink-linux-host run"));

    // 2. Doctor reports all 5 core components installed
    let report = collect_doctor_report(
        &DoctorOptions {
            bin_dir: Some(home_dir.join(".local/bin")),
            home_dir: Some(home_dir.clone()),
            json: true,
            strict: false,
        },
        "0.2.0",
    );
    assert!(report.pure_rust);
    assert!(report.installed);
    assert_eq!(report.components.len(), 5);
    assert!(report.components.iter().all(|c| c.found && c.executable));
    let human = format_doctor_human(&report);
    assert!(human.contains("Installation  : OK"));
    assert!(human.contains("piulink-linux-client"));
    assert!(human.contains("piulink-stream-host"));
    assert!(human.contains("piulink-direct"));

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
    assert!(!home_dir.join(".local/bin/piulink-direct").exists());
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
        min_glibc: None,
        max_glibc: None,
        json: false,
    };

    let staged = stage_deb_tree(&opts, &stage_dir).expect("stage_deb_tree should succeed");
    assert_eq!(staged.version, "0.2.0");
    assert_eq!(staged.binaries.len(), 7);
    assert!(staged.binaries.iter().any(|b| b == "piulink-direct"));

    // Verify all pure-Rust binaries and single desktop/systemd layout
    for bin in REQUIRED_SUITE_BINARIES {
        assert!(stage_dir.join("usr/bin").join(bin).is_file());
    }
    assert!(stage_dir.join("usr/bin/piulink-direct").is_file());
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
    assert!(control.contains("Depends: libc6 (>= 2.31)\n"));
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
    assert!(md5sums.contains("usr/bin/piulink-direct"));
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
    assert!(raw_str.contains("./usr/bin/piulink-direct"));
    assert!(raw_str.contains("./usr/share/applications/piulink.desktop"));
    let direct_hdr = raw
        .windows(b"./usr/bin/piulink-direct\0".len())
        .position(|w| w == b"./usr/bin/piulink-direct\0")
        .expect("piulink-direct ustar header in data.tar");
    assert_eq!(&raw[direct_hdr + 100..direct_hdr + 107], b"0000755");
}

#[test]
fn rejects_missing_piulink_direct_binary() {
    let tmp = TempDir::new("missing-direct");
    let bin_dir = tmp.path().join("bins");
    let out_dir = tmp.path().join("out");
    populate_fake_binaries(&bin_dir, DebArch::Amd64, false);
    fs::remove_file(bin_dir.join("piulink-direct")).expect("remove piulink-direct");

    let err = package_deb(&PackageDebOptions {
        bin_dir,
        out_dir,
        version: Some("0.2.9".to_string()),
        arch: DebArch::Amd64,
        licenses_dir: None,
        icon_path: None,
        readme_path: None,
        skip_elf_check: false,
        pure_rust_ar: true,
        min_glibc: None,
        max_glibc: None,
        json: false,
    })
    .err()
    .expect("package_deb must fail when piulink-direct is missing");
    assert!(err.contains("piulink-direct"), "unexpected error: {err}");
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
        min_glibc: None,
        max_glibc: None,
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
        min_glibc: None,
        max_glibc: None,
        json: false,
    });
    assert!(legacy_err.is_err());
    assert!(legacy_err.unwrap_err().contains("legacy non-Rust artifact"));
}

fn make_ready_probe() -> DoctorProbe {
    let components = CORE_COMPONENTS
        .iter()
        .map(|name| ComponentStatus {
            name: (*name).to_string(),
            found: true,
            path: Some(format!("/usr/bin/{name}")),
            executable: true,
        })
        .collect();
    DoctorProbe {
        components,
        suite_binary: ComponentStatus {
            name: "piulink-suite".to_string(),
            found: true,
            path: Some("/usr/bin/piulink-suite".to_string()),
            executable: true,
        },
        desktop_entry: Some("/usr/share/applications/piulink.desktop".to_string()),
        systemd_service: ServiceStatus {
            unit_name: SYSTEMD_UNIT_NAME.to_string(),
            unit_file: Some("/usr/lib/systemd/user/piulink-host.service".to_string()),
            enabled: "enabled".to_string(),
            active: "active".to_string(),
        },
        display: DisplayEnvironment {
            session_type: Some("x11".to_string()),
            wayland_display: None,
            x11_display: Some(":0".to_string()),
            xauthority: None,
            wayland_ready: false,
            x11_ready: true,
        },
        subsystems: vec![
            SubsystemCheck {
                name: "gtk-webkit-gui".to_string(),
                ready: true,
                detail: "/usr/lib/x86_64-linux-gnu/libgtk-3.so.0, /usr/lib/x86_64-linux-gnu/libwebkit2gtk-4.1.so.0".to_string(),
            },
            SubsystemCheck {
                name: "ffmpeg-decode".to_string(),
                ready: true,
                detail: "/usr/lib/x86_64-linux-gnu/libavcodec.so.60".to_string(),
            },
        ],
        legacy_artifacts: Vec::new(),
    }
}

#[test]
fn doctor_reports_degraded_and_nonzero_when_systemd_failed_or_gui_missing() {
    // Healthy baseline
    let ok_report = evaluate_doctor_report("0.2.9", make_ready_probe());
    assert_eq!(ok_report.overall_status, "READY");
    assert!(ok_report.healthy);
    assert!(ok_report.installed);
    assert!(ok_report.client_ready);
    assert!(ok_report.host_ready);
    assert!(doctor_exit_result(&ok_report, false).is_ok());
    assert!(doctor_exit_result(&ok_report, true).is_ok());
    let ok_human = format_doctor_human(&ok_report);
    assert!(ok_human.contains("Overall Status: READY"));
    assert!(ok_human.contains("Client GUI    : READY"));
    assert!(ok_human.contains("Host Service  : READY"));

    // B207 Case 1: systemd service active=failed must NOT report READY and must exit non-zero
    let mut failed_svc = make_ready_probe();
    failed_svc.systemd_service.active = "failed".to_string();
    let failed_report = evaluate_doctor_report("0.2.9", failed_svc);
    assert_eq!(failed_report.overall_status, "DEGRADED");
    assert!(!failed_report.healthy);
    assert!(failed_report.installed);
    assert!(failed_report.client_ready);
    assert!(!failed_report.host_ready);
    assert!(failed_report.warnings.iter().any(|w| w.contains("failed state")));
    assert!(doctor_exit_result(&failed_report, false).is_err());
    assert!(doctor_exit_result(&failed_report, true).is_err());
    let failed_human = format_doctor_human(&failed_report);
    assert!(failed_human.contains("Overall Status: DEGRADED"));
    assert!(!failed_human.contains("Overall Status: READY"));
    assert!(failed_human.contains("Host Service  : FAILED"));

    // B207 Case 2: GUI runtime libs missing must NOT report READY and must fail --strict
    let mut missing_gui = make_ready_probe();
    missing_gui.subsystems[0].ready = false;
    missing_gui.subsystems[0].detail = "GTK3/WebKit2GTK runtime libraries not found".to_string();
    let gui_report = evaluate_doctor_report("0.2.9", missing_gui);
    assert_eq!(gui_report.overall_status, "DEGRADED");
    assert!(!gui_report.healthy);
    assert!(gui_report.installed);
    assert!(!gui_report.client_ready);
    assert!(gui_report.host_ready);
    assert!(gui_report.warnings.iter().any(|w| w.contains("gtk-webkit-gui")));
    assert!(doctor_exit_result(&gui_report, true).is_err());
    let gui_human = format_doctor_human(&gui_report);
    assert!(gui_human.contains("Overall Status: DEGRADED"));
    assert!(gui_human.contains("Client GUI    : NOT READY"));
}

#[test]
fn deb_enforces_libc6_min_version_and_pulseaudio_utils_recommends() {
    // Default spec fields pass validation
    assert!(validate_deb_control_fields(DEB_DEPENDS, DEB_RECOMMENDS).is_ok());

    // Bare libc6 without minimum version must be rejected
    let bare_err = validate_deb_control_fields("libc6", DEB_RECOMMENDS).unwrap_err();
    assert!(bare_err.contains("minimum libc6 version"));

    // Missing pulseaudio-utils in Recommends must be rejected
    let missing_pa = validate_deb_control_fields("libc6 (>= 2.31)", "libpulse0, libx11-6")
        .unwrap_err();
    assert!(missing_pa.contains("pulseaudio-utils"));

    // ELF binary requiring GLIBC_2.38 automatically raises Depends to libc6 (>= 2.38)
    let tmp = TempDir::new("glibc-detect");
    let bin_dir = tmp.path().join("bins");
    let stage_dir = tmp.path().join("stage");
    let out_dir = tmp.path().join("out");
    populate_fake_binaries(&bin_dir, DebArch::Amd64, false);
    let mut elf_with_glibc = make_fake_elf64(DebArch::Amd64);
    elf_with_glibc.extend_from_slice(b"\0GLIBC_2.2.5\0GLIBC_2.38\0GLIBC_2.34\0");
    fs::write(bin_dir.join("piulink-linux-client"), &elf_with_glibc).unwrap();

    let opts = PackageDebOptions {
        bin_dir: bin_dir.clone(),
        out_dir: out_dir.clone(),
        version: Some("0.2.9".to_string()),
        arch: DebArch::Amd64,
        licenses_dir: None,
        icon_path: None,
        readme_path: None,
        skip_elf_check: false,
        pure_rust_ar: true,
        min_glibc: None,
        max_glibc: None,
        json: false,
    };
    stage_deb_tree(&opts, &stage_dir).expect("stage_deb_tree with GLIBC_2.38");
    let control = fs::read_to_string(stage_dir.join("DEBIAN/control")).unwrap();
    assert!(control.contains("Depends: libc6 (>= 2.38)\n"));
    assert!(control.contains("pulseaudio-utils"));

    // Explicitly passing --min-glibc lower than ELF requirement must fail
    let mut lower_opts = opts.clone();
    lower_opts.min_glibc = Some("2.31".to_string());
    let stage_dir2 = tmp.path().join("stage2");
    let err = stage_deb_tree(&lower_opts, &stage_dir2)
        .err()
        .expect("lower --min-glibc must fail");
    assert!(err.contains("lower than ELF required GLIBC_2.38"));

    // Explicitly passing --max-glibc lower than effective glibc must fail
    let mut max_fail_opts = opts.clone();
    max_fail_opts.max_glibc = Some("2.35".to_string());
    let stage_dir3 = tmp.path().join("stage3");
    let max_err = stage_deb_tree(&max_fail_opts, &stage_dir3)
        .err()
        .expect("lower --max-glibc must fail");
    assert!(max_err.contains("exceeds --max-glibc (2.35)"));

    // Passing --max-glibc matching effective glibc must succeed
    let mut max_ok_opts = opts;
    max_ok_opts.max_glibc = Some("2.38".to_string());
    let stage_dir4 = tmp.path().join("stage4");
    stage_deb_tree(&max_ok_opts, &stage_dir4).expect("matching --max-glibc must succeed");
}
