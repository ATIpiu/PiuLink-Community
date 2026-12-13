//! Pure-Rust replacement for `apps/windows-suite/first-install/RestoreBundle.cs`.
//! Reconstructs WiX CABs via `wixnative.exe` + SHA-256 verification and assembles the offline bundle.

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use uuid::Uuid;

/// Computes the lowercase hex SHA-256 digest of a file.
fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Atomically replaces `dst` with `src` using
/// `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` on Windows
/// and `fs::rename` on non-Windows platforms.
fn atomic_replace_file(src: &Path, dst: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let src_w: Vec<u16> = src
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dst_w: Vec<u16> = dst
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let ok = unsafe {
            MoveFileExW(
                src_w.as_ptr(),
                dst_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            return Err(err)
                .with_context(|| format!("atomic replace {} -> {}", src.display(), dst.display()));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::rename(src, dst)
            .with_context(|| format!("rename {} -> {}", src.display(), dst.display()))?;
        Ok(())
    }
}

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
    cab.sync_all()?;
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

        let input = match inputs.get_mut(source_name) {
            Some(file) => file,
            None => {
                let safe_path = validate_safe_rel_path(root, source_name)?;
                let file = File::open(&safe_path)?;
                inputs.insert(source_name.to_string(), file);
                inputs.get_mut(source_name).unwrap()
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
    result.sync_all()?;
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

    let root = match std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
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

    fn temp_test_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn assembles_and_verifies_sha256_bundle() {
        let dir = temp_test_dir("piulink-restore-bundle-test");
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

        let out_dir = dir.join("out");
        let out = out_dir.join("PiuLink.Setup.exe");
        restore_bundle(&dir, &out).unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"HEADER_BYTES5678");

        // Idempotent second run when SHA-256 already matches.
        restore_bundle(&dir, &out).unwrap();

        let leftovers: Vec<_> = fs::read_dir(&out_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "expected no leftover .tmp files");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_traversal_absolute_drive_and_control_char_paths() {
        let dir = temp_test_dir("piulink-restore-bundle-sec");

        assert!(validate_safe_rel_path(&dir, "../escape.bin").is_err());
        assert!(validate_safe_rel_path(&dir, r"sub\..\..\escape.bin").is_err());
        assert!(validate_safe_rel_path(&dir, r"C:\Windows\System32\cmd.exe").is_err());
        assert!(validate_safe_rel_path(&dir, "/etc/passwd").is_err());
        assert!(validate_safe_rel_path(&dir, ".").is_err());
        assert!(validate_safe_rel_path(&dir, "./partA.bin").is_err());
        assert!(validate_safe_rel_path(&dir, "").is_err());
        assert!(validate_safe_rel_path(&dir, "bad\npath.bin").is_err());
        assert!(validate_safe_rel_path(&dir, "bad\rpath.bin").is_err());
        assert!(validate_safe_rel_path(&dir, "bad\0path.bin").is_err());
        assert!(validate_safe_rel_path(&dir, "bad\tpath.bin").is_err());

        assert!(validate_cabinet_name("").is_err());
        assert!(validate_cabinet_name(".").is_err());
        assert!(validate_cabinet_name("..").is_err());
        assert!(validate_cabinet_name("../evil").is_err());
        assert!(validate_cabinet_name("a/b").is_err());
        assert!(validate_cabinet_name(r"a\b").is_err());
        assert!(validate_cabinet_name("C:evil").is_err());
        assert!(validate_cabinet_name("cab\n1").is_err());
        assert!(validate_cabinet_name("cab1").is_ok());

        assert!(validate_no_control_chars("id", "").is_err());
        assert!(validate_no_control_chars("id", "ok\ninjected").is_err());
        assert!(validate_no_control_chars("id", "ok\rinjected").is_err());
        assert!(validate_no_control_chars("id", "ok\0injected").is_err());
        assert!(validate_no_control_chars("id", "ok\x1finjected").is_err());
        assert!(validate_no_control_chars("id", "file_id_01").is_ok());

        assert!(validate_safe_rel_path(&dir, "partA.bin").is_ok());
        assert!(validate_safe_rel_path(&dir, "nested/partB.bin").is_ok());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_reparse_point_traversal() {
        let dir = temp_test_dir("piulink-restore-bundle-reparse");
        let outside = temp_test_dir("piulink-restore-bundle-outside");
        fs::write(outside.join("secret.bin"), b"SECRET").unwrap();

        let normal_file = dir.join("normal.bin");
        fs::write(&normal_file, b"OK").unwrap();
        assert!(!is_reparse_point(&fs::symlink_metadata(&normal_file).unwrap()));

        let link_dir = dir.join("junction_dir");

        #[cfg(windows)]
        {
            let status = Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &link_dir.to_string_lossy(),
                    &outside.to_string_lossy(),
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("spawn cmd mklink /J");
            assert!(status.success(), "mklink /J failed with {status}");
        }

        #[cfg(not(windows))]
        {
            std::os::unix::fs::symlink(&outside, &link_dir).expect("create unix symlink");
        }

        let meta = fs::symlink_metadata(&link_dir).unwrap();
        assert!(is_reparse_point(&meta), "expected link_dir to be a reparse point / symlink");
        assert!(validate_safe_rel_path(&dir, "junction_dir").is_err());
        assert!(validate_safe_rel_path(&dir, "junction_dir/secret.bin").is_err());

        // Remove junction/symlink before cleaning up directories.
        let _ = fs::remove_dir(&link_dir).or_else(|_| fs::remove_file(&link_dir));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn sha256_verification_matches_known_digest_and_rejects_mismatch() {
        let dir = temp_test_dir("piulink-restore-bundle-sha");
        let sample = dir.join("abc.bin");
        fs::write(&sample, b"abc").unwrap();
        assert_eq!(
            sha256_file(&sample).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        fs::write(dir.join("partA.bin"), b"ACTUAL_BYTES").unwrap();
        fs::write(dir.join("layout.tsv"), "partA.bin\t0\t12\n").unwrap();
        fs::write(
            dir.join("sha256.txt"),
            "0000000000000000000000000000000000000000000000000000000000000000\n",
        )
        .unwrap();

        let out_dir = dir.join("out");
        let out = out_dir.join("PiuLink.Setup.exe");
        let err = restore_bundle(&dir, &out).unwrap_err();
        assert!(
            err.to_string().contains("SHA-256 mismatch"),
            "unexpected error: {err}"
        );
        assert!(!out.exists(), "target must not be created on hash mismatch");
        let leftovers: Vec<_> = fs::read_dir(&out_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp file must be cleaned up on failure");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_replace_overwrites_existing_target_cleanly() {
        let dir = temp_test_dir("piulink-restore-bundle-atomic");
        let dst = dir.join("target.exe");
        let src = dir.join("target.exe.new.tmp");

        fs::write(&dst, b"OLD_VERSION").unwrap();
        {
            let mut f = File::create_new(&src).unwrap();
            f.write_all(b"NEW_VERSION_PAYLOAD").unwrap();
            f.flush().unwrap();
            f.sync_all().unwrap();
        }

        atomic_replace_file(&src, &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"NEW_VERSION_PAYLOAD");
        assert!(!src.exists(), "source temp file should be moved into dst");

        // Also test full restore_bundle replacing an existing stale target file.
        fs::write(dir.join("chunk.bin"), b"FRESH_INSTALLER_DATA").unwrap();
        fs::write(dir.join("layout.tsv"), "chunk.bin\t0\t20\n").unwrap();
        let expected_sha = sha256_file(&dir.join("chunk.bin")).unwrap();
        fs::write(dir.join("sha256.txt"), format!("{expected_sha}\n")).unwrap();

        restore_bundle(&dir, &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"FRESH_INSTALLER_DATA");

        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "expected no leftover .tmp files");

        let _ = fs::remove_dir_all(&dir);
    }
}
