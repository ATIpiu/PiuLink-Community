//! Pure-Rust replacement for `apps/windows-suite/first-install/RestoreBundle.cs`.
//! Reconstructs WiX CABs via `wixnative.exe` + SHA-256 verification and assembles the offline bundle.

use anyhow::{bail, Context, Result};
use piulink_host_core::config::atomic_replace_file;
use piulink_host_core::install::sha256_file;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use uuid::Uuid;

#[cfg(windows)]
fn is_reparse_point(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
fn is_reparse_point(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

fn validate_no_control_chars(label: &str, value: &str) -> Result<()> {
    if value.is_empty()
        || value.contains(['\r', '\n', '\0'])
        || value.chars().any(char::is_control)
    {
        bail!("Invalid {label}: empty or contains control characters.");
    }
    Ok(())
}

fn validate_cabinet_name(name: &str) -> Result<()> {
    validate_no_control_chars("cabinet name", name)?;
    if name == "."
        || name == ".."
        || name.contains(['/', '\\', ':'])
        || name.contains("..")
    {
        bail!("Invalid cabinet name: {name}");
    }
    Ok(())
}

fn validate_safe_rel_path(base: &Path, raw: &str) -> Result<PathBuf> {
    validate_no_control_chars("relative path", raw)?;
    let rel = Path::new(raw);
    let mut joined = base.to_path_buf();
    let mut has_component = false;
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => {
                has_component = true;
                joined.push(seg);
                if let Ok(meta) = fs::symlink_metadata(&joined) {
                    if is_reparse_point(&meta) {
                        bail!("Refusing to traverse reparse point: {}", joined.display());
                    }
                }
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) | Component::CurDir => {
                bail!("Unsafe path component in manifest entry: {raw}");
            }
        }
    }
    if !has_component {
        bail!("Empty relative path in manifest entry.");
    }
    Ok(joined)
}

fn restore_cabinet(root: &Path, name: &str, expected_sha256: &str) -> Result<()> {
    validate_cabinet_name(name)?;
    let tsv_path = root.join(format!("{name}.tsv"));
    let tsv_content = fs::read_to_string(&tsv_path)
        .with_context(|| format!("read {}", tsv_path.display()))?;
    let rows: Vec<&str> = tsv_content.lines().collect();
    let output_path = root.join(format!("{name}.cab"));

    // Validate every TSV row BEFORE spawning wixnative.exe.
    let files_root = root.join("files");
    let mut validated_rows: Vec<(PathBuf, &str)> = Vec::with_capacity(rows.len());
    for row in &rows {
        let mut parts = row.split('\t');
        let rel = parts.next().unwrap_or_default();
        let id = parts.next().unwrap_or_default();
        validate_no_control_chars("cabinet entry id", id)?;
        let full = validate_safe_rel_path(&files_root, rel)?;
        validated_rows.push((full, id));
    }

    let mut child = Command::new(root.join("wixnative.exe"))
        .args([
            "smartcab",
            &format!("{name}.cab"),
            "3",
            &validated_rows.len().to_string(),
            "0",
            "0",
        ])
        .current_dir(root)
        .stdin(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn wixnative.exe for {name}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        writeln!(stdin, ":")?;
        for (full, id) in &validated_rows {
            writeln!(stdin, "{}\t{}", full.display(), id)?;
        }
        writeln!(stdin)?;
    }

    let status = child.wait()?;
    if !status.success() {
        bail!("Unable to rebuild cabinet {name} (exit {status})");
    }

    // Preserve original directory header bytes, then verify full SHA-256.
    let header = fs::read(root.join(format!("{name}.header")))?;
    let mut cab = OpenOptions::new().write(true).open(&output_path)?;
    cab.seek(SeekFrom::Start(0))?;
    cab.write_all(&header)?;
    cab.flush()?;
    drop(cab);

    let actual = sha256_file(&output_path)?;
    if !actual.eq_ignore_ascii_case(expected_sha256.trim()) {
        bail!("Cabinet verification failed: {name} (expected {expected_sha256}, got {actual})");
    }
    Ok(())
}

fn assemble(root: &Path, output: &Path) -> Result<()> {
    let layout = fs::read_to_string(root.join("layout.tsv"))?;
    let mut inputs: HashMap<String, File> = HashMap::new();
    let mut result = File::create_new(output)?;
    let mut buffer = vec![0u8; 64 * 1024];

    for line in layout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() < 3 {
            bail!("Malformed layout.tsv row: {line}");
        }
        let source_name = fields[0];
        let offset: u64 = fields[1].parse()?;
        let mut remaining: usize = fields[2].parse()?;

        let input = match inputs.entry(source_name.to_string()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let safe_path = validate_safe_rel_path(root, source_name)?;
                let file = File::open(&safe_path)?;
                entry.insert(file)
            }
        };
        input.seek(SeekFrom::Start(offset))?;
        while remaining > 0 {
            let chunk = remaining.min(buffer.len());
            let read = input.read(&mut buffer[..chunk])?;
            if read == 0 {
                bail!("Unexpected EOF while reading {source_name}");
            }
            result.write_all(&buffer[..read])?;
            remaining -= read;
        }
    }
    result.flush()?;
    Ok(())
}

fn restore_bundle(root: &Path, target: &Path) -> Result<()> {
    let expected_hash = fs::read_to_string(root.join("sha256.txt"))?
        .trim()
        .to_ascii_lowercase();
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    if target.is_file() && sha256_file(target)? == expected_hash {
        return Ok(());
    }

    let cabinets_path = root.join("cabinets.tsv");
    if cabinets_path.is_file() {
        for line in fs::read_to_string(&cabinets_path)?.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 2 {
                restore_cabinet(root, parts[0], parts[1])?;
            }
        }
    }

    let tmp = PathBuf::from(format!("{}.{}.tmp", target.display(), Uuid::new_v4().simple()));
    let res = (|| -> Result<()> {
        assemble(root, &tmp)?;
        let actual = sha256_file(&tmp)?;
        if actual != expected_hash {
            bail!("Installer SHA-256 mismatch (expected {expected_hash}, got {actual}).");
        }
        atomic_replace_file(&tmp, target)?;
        Ok(())
    })();

    if tmp.exists() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 1 {
        eprintln!("Usage: piulink-restore-bundle <output-installer-path>");
        return ExitCode::from(2);
    }

    let root = match std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        Some(dir) => dir,
        None => {
            eprintln!("Unable to determine executable directory.");
            return ExitCode::FAILURE;
        }
    };
    let target = PathBuf::from(&args[0]);
    match restore_bundle(&root, &target) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembles_and_verifies_sha256_bundle() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-restore-bundle-test-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("partA.bin"), b"HEADER_BYTES_1234").unwrap();
        fs::write(dir.join("partB.bin"), b"PAYLOAD_5678").unwrap();
        fs::write(
            dir.join("layout.tsv"),
            "partA.bin\t0\t12\npartB.bin\t8\t4\n",
        )
        .unwrap();
        // Expected assembled content: b"HEADER_BYTES5678"
        let expected_file = dir.join("expected.bin");
        fs::write(&expected_file, b"HEADER_BYTES5678").unwrap();
        let expected_sha = sha256_file(&expected_file).unwrap();
        fs::write(dir.join("sha256.txt"), format!("{expected_sha}\n")).unwrap();

        let out = dir.join("out").join("PiuLink.Setup.exe");
        restore_bundle(&dir, &out).unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"HEADER_BYTES5678");
        // Idempotent second run when SHA-256 already matches.
        restore_bundle(&dir, &out).unwrap();

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_traversal_absolute_drive_and_control_char_paths() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-restore-bundle-sec-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();

        assert!(validate_safe_rel_path(&dir, "../escape.bin").is_err());
        assert!(validate_safe_rel_path(&dir, r"sub\..\..\escape.bin").is_err());
        assert!(validate_safe_rel_path(&dir, r"C:\Windows\System32\cmd.exe").is_err());
        assert!(validate_safe_rel_path(&dir, "/etc/passwd").is_err());
        assert!(validate_safe_rel_path(&dir, "bad\npath.bin").is_err());
        assert!(validate_safe_rel_path(&dir, "bad\rpath.bin").is_err());
        assert!(validate_cabinet_name("../evil").is_err());
        assert!(validate_cabinet_name("a/b").is_err());
        assert!(validate_no_control_chars("id", "ok\ninjected").is_err());
        assert!(validate_safe_rel_path(&dir, "partA.bin").is_ok());

        let _ = fs::remove_dir_all(&dir);
    }
}
