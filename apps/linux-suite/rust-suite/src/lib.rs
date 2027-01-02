pub mod deb;
pub mod doctor;
pub mod lifecycle;
pub mod md5;
pub mod spec;

use std::path::PathBuf;

use crate::deb::{package_deb, PackageDebOptions};
use crate::doctor::{
    collect_doctor_report, doctor_exit_result, format_doctor_human, DoctorOptions,
};
use crate::lifecycle::{
    install_user, setup_suite, uninstall_user, InstallUserOptions, SetupOptions,
    UninstallUserOptions,
};
use crate::spec::{discover_repo_root, read_suite_version, DebArch, HostMode};

pub fn usage() -> &'static str {
    "PiuLink Integrated Linux Suite (Pure Rust)\n\n\
     USAGE:\n\
       piulink-suite <COMMAND> [OPTIONS]\n\n\
     COMMANDS:\n\
       status          Check suite components, systemd service, and display/media readiness\n\
       update          Check or download a verified package via update check|download [seed]\n\
       doctor          Alias for status with full diagnostics\n\
       setup [MODE]    Configure pure-Rust host + client + systemd unit + .desktop entry\n\
                       MODE: desktop (default), niri, or headless\n\
       install-user    Install pure-Rust suite binaries, icon, .desktop entry, and systemd unit\n\
       uninstall-user  Remove user-installed suite binaries and launchers (keeps config by default)\n\
       package-deb     Build integrated piulink-suite_<version>_<arch>.deb from pure-Rust binaries\n\
       version         Print suite version\n\
       help            Show this help message\n\n\
     COMMON OPTIONS:\n\
       --bin-dir <DIR>       Directory containing pure-Rust suite binaries\n\
       --out <DIR>           Output directory for package-deb\n\
       --home <DIR>          Override user home directory\n\
       --version <VER>       Override package version (default: apps/linux-suite/VERSION)\n\
       --arch <amd64|arm64>  Target Debian architecture (default: amd64)\n\
       --min-glibc <VER>     Minimum libc6 version constraint for package-deb (e.g. 2.31)\n\
       --max-glibc <VER>     Fail package-deb if effective libc6 requirement exceeds VER (e.g. 2.35)\n\
       --strict              Exit non-zero in doctor/status unless both client and host are READY\n\
       --json                Emit structured JSON output\n"
}

fn next_value(args: &[String], idx: &mut usize, flag: &str) -> Result<String, String> {
    *idx += 1;
    args.get(*idx)
        .cloned()
        .ok_or_else(|| format!("missing value for {flag}"))
}

pub fn run_cli(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        println!("{}", usage());
        return Ok(());
    }

    let cmd = args[0].as_str();
    let rest = &args[1..];
    let suite_version = read_suite_version(discover_repo_root().as_deref());

    match cmd {
        "-h" | "--help" | "help" => {
            println!("{}", usage());
            Ok(())
        }
        "-V" | "--version" | "version" => {
            println!("{suite_version}");
            Ok(())
        }
        "update" => {
            if !matches!(rest.first().map(String::as_str), Some("check" | "download")) {
                return Err("usage: piulink-suite update check | download [seed]".into());
            }
            let host = std::env::current_exe().map_err(|e| e.to_string())?
                .with_file_name("piulink-linux-host");
            let rc = std::process::Command::new(host).args(args).status().map_err(|e| e.to_string())?;
            if rc.success() { Ok(()) } else { Err(format!("update command exited with {rc}")) }
        }
        "status" | "doctor" => {
            let mut opts = DoctorOptions::default();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => opts.json = true,
                    "--strict" => opts.strict = true,
                    "--bin-dir" => opts.bin_dir = Some(PathBuf::from(next_value(rest, &mut i, "--bin-dir")?)),
                    "--home" => opts.home_dir = Some(PathBuf::from(next_value(rest, &mut i, "--home")?)),
                    "-h" | "--help" => {
                        println!("{}", usage());
                        return Ok(());
                    }
                    other => return Err(format!("unknown option '{other}' for '{cmd}'")),
                }
                i += 1;
            }
            let report = collect_doctor_report(&opts, &suite_version);
            if opts.json {
                let text = serde_json::to_string_pretty(&report)
                    .map_err(|e| format!("failed to serialize doctor report: {e}"))?;
                println!("{text}");
            } else {
                print!("{}", format_doctor_human(&report));
            }
            doctor_exit_result(&report, opts.strict)
        }
        "setup" => {
            let mut mode = HostMode::Desktop;
            let mut home_dir = None;
            let mut bin_dir = None;
            let mut enable_service = false;
            let mut skip_host_cmd = false;
            let mut skip_systemctl = false;
            let mut json = false;
            let mut mode_set = false;

            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--json" => json = true,
                    "--enable-service" => enable_service = true,
                    "--skip-host-cmd" => skip_host_cmd = true,
                    "--skip-systemctl" => skip_systemctl = true,
                    "--home" => home_dir = Some(PathBuf::from(next_value(rest, &mut i, "--home")?)),
                    "--bin-dir" => bin_dir = Some(PathBuf::from(next_value(rest, &mut i, "--bin-dir")?)),
                    "-h" | "--help" => {
                        println!("{}", usage());
                        return Ok(());
                    }
                    arg if !arg.starts_with('-') && !mode_set => {
                        mode = HostMode::parse(arg)?;
                        mode_set = true;
                    }
                    other => return Err(format!("unknown argument '{other}' for 'setup'")),
                }
                i += 1;
            }

            let opts = SetupOptions {
                mode,
                home_dir,
                bin_dir,
                enable_service,
                skip_host_cmd,
                skip_systemctl,
                json,
            };
            let result = setup_suite(&opts, &suite_version)?;
            if opts.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result)
                        .map_err(|e| format!("failed to serialize setup result: {e}"))?
                );
            } else {
                println!(
                    "Configured PiuLink Linux Suite v{} in '{}' mode (pure Rust).",
                    result.suite_version, result.mode
                );
                println!("  Config        : {}", result.config_path);
                println!("  Desktop entry : {}", result.desktop_entry);
                println!("  Systemd unit  : {}", result.systemd_unit);
                for note in &result.notes {
                    println!("  Note          : {note}");
                }
                if !result.service_enabled {
                    println!("\nTo start the host service now, run:");
                    println!("  systemctl --user enable --now piulink-host.service");
                }
            }
            Ok(())
        }
        "install-user" => {
            let mut bin_dir: Option<PathBuf> = None;
            let mut home_dir: Option<PathBuf> = None;
            let mut icon_path: Option<PathBuf> = None;
            let mut dry_run = false;
            let mut skip_systemctl = false;
            let mut json = false;

            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--bin-dir" => bin_dir = Some(PathBuf::from(next_value(rest, &mut i, "--bin-dir")?)),
                    "--home" => home_dir = Some(PathBuf::from(next_value(rest, &mut i, "--home")?)),
                    "--icon" => icon_path = Some(PathBuf::from(next_value(rest, &mut i, "--icon")?)),
                    "--dry-run" => dry_run = true,
                    "--skip-systemctl" => skip_systemctl = true,
                    "--json" => json = true,
                    "-h" | "--help" => {
                        println!("{}", usage());
                        return Ok(());
                    }
                    other => return Err(format!("unknown option '{other}' for 'install-user'")),
                }
                i += 1;
            }

            let bin_dir = bin_dir.ok_or_else(|| {
                "install-user requires --bin-dir <dir> containing the pure-Rust suite binaries"
                    .to_string()
            })?;

            let opts = InstallUserOptions {
                bin_dir,
                home_dir,
                icon_path,
                dry_run,
                skip_systemctl,
                json,
            };
            let result = install_user(&opts)?;
            if opts.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result)
                        .map_err(|e| format!("failed to serialize install-user result: {e}"))?
                );
            } else {
                println!(
                    "Installed {} pure-Rust suite binaries to {}",
                    result.installed_binaries.len(),
                    result.bin_dir
                );
                println!("  Desktop entry : {}", result.desktop_entry);
                println!("  Systemd unit  : {}", result.systemd_unit);
                if let Some(icon) = &result.icon_installed {
                    println!("  Icon          : {icon}");
                }
                for note in &result.notes {
                    println!("  Note          : {note}");
                }
            }
            Ok(())
        }
        "uninstall-user" => {
            let mut home_dir: Option<PathBuf> = None;
            let mut purge_config = false;
            let mut dry_run = false;
            let mut skip_systemctl = false;
            let mut json = false;

            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--home" => home_dir = Some(PathBuf::from(next_value(rest, &mut i, "--home")?)),
                    "--purge-config" => purge_config = true,
                    "--dry-run" => dry_run = true,
                    "--skip-systemctl" => skip_systemctl = true,
                    "--json" => json = true,
                    "-h" | "--help" => {
                        println!("{}", usage());
                        return Ok(());
                    }
                    other => return Err(format!("unknown option '{other}' for 'uninstall-user'")),
                }
                i += 1;
            }

            let opts = UninstallUserOptions {
                home_dir,
                purge_config,
                dry_run,
                skip_systemctl,
                json,
            };
            let result = uninstall_user(&opts)?;
            if opts.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result)
                        .map_err(|e| format!("failed to serialize uninstall-user result: {e}"))?
                );
            } else {
                println!(
                    "Removed {} user-installed PiuLink suite item(s) from {}",
                    result.removed_paths.len(),
                    result.home_dir
                );
                for note in &result.notes {
                    println!("  Note: {note}");
                }
            }
            Ok(())
        }
        "package-deb" => {
            let mut bin_dir: Option<PathBuf> = None;
            let mut out_dir: Option<PathBuf> = None;
            let mut version: Option<String> = None;
            let mut arch = DebArch::Amd64;
            let mut licenses_dir: Option<PathBuf> = None;
            let mut icon_path: Option<PathBuf> = None;
            let mut readme_path: Option<PathBuf> = None;
            let mut skip_elf_check = false;
            let mut pure_rust_ar = false;
            let mut min_glibc: Option<String> = None;
            let mut max_glibc: Option<String> = None;
            let mut json = false;

            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--bin-dir" => bin_dir = Some(PathBuf::from(next_value(rest, &mut i, "--bin-dir")?)),
                    "--out" => out_dir = Some(PathBuf::from(next_value(rest, &mut i, "--out")?)),
                    "--version" => version = Some(next_value(rest, &mut i, "--version")?),
                    "--arch" => arch = DebArch::parse(&next_value(rest, &mut i, "--arch")?)?,
                    "--licenses" => licenses_dir = Some(PathBuf::from(next_value(rest, &mut i, "--licenses")?)),
                    "--icon" => icon_path = Some(PathBuf::from(next_value(rest, &mut i, "--icon")?)),
                    "--readme" => readme_path = Some(PathBuf::from(next_value(rest, &mut i, "--readme")?)),
                    "--skip-elf-check" => skip_elf_check = true,
                    "--pure-rust-ar" => pure_rust_ar = true,
                    "--min-glibc" => min_glibc = Some(next_value(rest, &mut i, "--min-glibc")?),
                    "--max-glibc" => max_glibc = Some(next_value(rest, &mut i, "--max-glibc")?),
                    "--json" => json = true,
                    "-h" | "--help" => {
                        println!("{}", usage());
                        return Ok(());
                    }
                    other => return Err(format!("unknown option '{other}' for 'package-deb'")),
                }
                i += 1;
            }

            let bin_dir = bin_dir.ok_or_else(|| {
                "package-deb requires --bin-dir <dir> containing the pure-Rust suite binaries"
                    .to_string()
            })?;
            let out_dir = out_dir.ok_or_else(|| {
                "package-deb requires --out <dir> for the generated .deb package".to_string()
            })?;

            let opts = PackageDebOptions {
                bin_dir,
                out_dir,
                version,
                arch,
                licenses_dir,
                icon_path,
                readme_path,
                skip_elf_check,
                pure_rust_ar,
                min_glibc,
                max_glibc,
                json,
            };
            let result = package_deb(&opts)?;
            if opts.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result)
                        .map_err(|e| format!("failed to serialize package-deb result: {e}"))?
                );
            } else {
                println!(
                    "Built {} ({} bytes, builder={}, binaries={})",
                    result.output_path,
                    result.size_bytes,
                    result.builder,
                    result.binaries.join(",")
                );
            }
            Ok(())
        }
        other => Err(format!("unknown command '{other}'. Run 'piulink-suite --help'.")),
    }
}
