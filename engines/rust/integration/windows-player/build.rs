use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");
    println!("cargo:rerun-if-env-changed=RC_EXE");
    println!("cargo:rerun-if-changed=../../../../apps/windows-client/rust-client/installer-version.txt");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let version_str = fs::read_to_string("../../../../apps/windows-client/rust-client/installer-version.txt")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string()));

    embed_version_resource(
        &version_str,
        "PiuLink Stream Player",
        "PiuLink",
        "ATIPiu Labs",
        "PiuLink-Stream-Rust.exe",
    );
}

fn parse_version_quad(v: &str) -> (u16, u16, u16, u16) {
    let clean = v
        .split(['-', '+'])
        .next()
        .unwrap_or(v)
        .trim_start_matches('v');
    let mut parts = clean.split('.').map(|p| p.parse::<u16>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(path) = env::var("RC_EXE") {
        let p = PathBuf::from(path);
        if p.is_file() {
            return Some(p);
        }
    }
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };
    let kits_root = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let entries = fs::read_dir(kits_root).ok()?;
    let mut versions: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    for dir in versions.into_iter().rev() {
        let candidate = dir.join(arch).join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn embed_version_resource(
    version: &str,
    description: &str,
    product: &str,
    company: &str,
    original_filename: &str,
) {
    let Some(rc_exe) = find_rc_exe() else {
        println!(
            "cargo:warning=rc.exe not found; skipping Windows VERSIONINFO embedding for {original_filename}"
        );
        return;
    };
    let Ok(out_dir) = env::var("OUT_DIR") else {
        println!(
            "cargo:warning=OUT_DIR not set; skipping Windows VERSIONINFO embedding for {original_filename}"
        );
        return;
    };
    let out_dir = PathBuf::from(out_dir);
    let (maj, min, pat, bld) = parse_version_quad(version);
    let ver_display = format!("{maj}.{min}.{pat}.{bld}");
    let rc_content = format!(
        r#"1 VERSIONINFO
FILEVERSION {maj},{min},{pat},{bld}
PRODUCTVERSION {maj},{min},{pat},{bld}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x00040004L
FILETYPE 0x00000001L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "{company}\0"
            VALUE "FileDescription", "{description}\0"
            VALUE "FileVersion", "{ver_display}\0"
            VALUE "OriginalFilename", "{original_filename}\0"
            VALUE "ProductName", "{product}\0"
            VALUE "ProductVersion", "{version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    );
    let rc_path = out_dir.join("piulink_version.rc");
    let res_path = out_dir.join("piulink_version.res");
    if let Err(err) = fs::write(&rc_path, rc_content) {
        println!(
            "cargo:warning=failed to write version resource script {}: {err}",
            rc_path.display()
        );
        return;
    }
    match Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_path)
        .arg(&rc_path)
        .status()
    {
        Ok(status) if status.success() && res_path.is_file() => {
            println!("cargo:rustc-link-arg-bins={}", res_path.display());
        }
        Ok(status) => {
            println!(
                "cargo:warning=rc.exe ({}) failed for {original_filename} with status {status}",
                rc_exe.display()
            );
        }
        Err(err) => {
            println!(
                "cargo:warning=failed to execute rc.exe ({}) for {original_filename}: {err}",
                rc_exe.display()
            );
        }
    }
}
