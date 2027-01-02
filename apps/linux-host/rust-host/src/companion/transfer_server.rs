//! Pure-Rust mTLS File Transfer receiver (TCP 48012) for PiuLink Linux Host.
//!
//! Wire-compatible with `crates/piulink-host-core/src/file_transfer/server.rs`:
//! - Accepts `PIULINK1` (V1 file) and `PIULINK2` (V2 file with 28-byte `DropExtensionV2`).
//! - Authenticates client mTLS certificate against `HostState` paired fingerprints
//!   and verifies the per-device `transfer_token` issued by `POST /v1/transfer/pair`.
//! - Saves dropped files to `~/Desktop` (when V2 drop coordinates are valid and Desktop exists)
//!   or `~/Downloads/PiuLink` inbox with atomic collision-safe naming (`file (2).ext`).
//! - Replies with `[1u8][meta_len: u16 BE][meta_json]` for V2, or `[1u8]` for V1.

use super::auth::match_paired_client_cert;
use super::server::is_transient_accept_error;
use super::CompanionServerConfig;
use crate::host_state::{
    load_paired_fingerprints_from_file, HostStateData, FILE_TRANSFER_PORT,
};
use anyhow::{bail, Result};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde::Serialize;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use uuid::Uuid;

const MAGIC_FILE_V1: &[u8; 8] = b"PIULINK1";
const MAGIC_FILE_V2: &[u8; 8] = b"PIULINK2";
const MAGIC_DIR_V1: &[u8; 8] = b"PIUDIR01";
const MAGIC_DIR_V2: &[u8; 8] = b"PIUDIR02";
const MAGIC_DIR_ALIAS: &[u8; 8] = b"PIULINKD";
const ARCHIVE_MAGIC_DIR: &[u8; 8] = b"PIUTREE1";
const V2_EXTENSION_BYTES: usize = 28;
const DROP_FLAG_RESOLVE_CURSOR_DIR: u32 = 1 << 0;
const MAX_TRANSFER_BYTES: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB
const MAX_DIRECTORY_BYTES: u64 = 16 * 1024 * 1024 * 1024; // 16 GiB
const MAX_FILENAME_BYTES: usize = 200;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferAckMetaV2 {
    resolved_dir: String,
    target_kind: String,
    file_name: String,
}

pub(super) struct LinuxFileTransferServer {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl LinuxFileTransferServer {
    pub(super) fn start(
        bind_ip: IpAddr,
        state: Arc<RwLock<CompanionServerConfig>>,
        tls_config: Arc<RwLock<Arc<ServerConfig>>>,
    ) -> Result<Self> {
        let addr = SocketAddr::new(bind_ip, FILE_TRANSFER_PORT);
        let listener = TcpListener::bind(addr).or_else(|_| {
            TcpListener::bind(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                FILE_TRANSFER_PORT,
            ))
        })?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();

        let thread = thread::Builder::new()
            .name("linux-ft-server".to_string())
            .spawn(move || {
                let mut backoff = Duration::from_millis(50);
                while !stop_flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _peer)) => {
                            backoff = Duration::from_millis(50);
                            let st = state.clone();
                            let tls = match tls_config.read() {
                                Ok(g) => g.clone(),
                                Err(_) => continue,
                            };
                            let _ = thread::Builder::new()
                                .name("linux-ft-conn".to_string())
                                .spawn(move || {
                                    if let Err(err) = handle_connection(stream, &st, tls) {
                                        eprintln!(
                                            "[piulink-linux-host] file transfer error: {err}"
                                        );
                                    }
                                });
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(25));
                        }
                        Err(e) if is_transient_accept_error(&e) => {
                            thread::sleep(backoff);
                            backoff = (backoff * 2).min(Duration::from_secs(1));
                        }
                        Err(e) => {
                            eprintln!(
                                "[piulink-linux-host] file transfer accept fatal error: {e}"
                            );
                            break;
                        }
                    }
                }
            })?;

        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }

    pub(super) fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LinuxFileTransferServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn truncate_utf8_at_char_boundary(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn sanitize_filename(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("received-file")
        .trim();
    let mut cleaned: String = base
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control()
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    cleaned = cleaned.trim_end_matches([' ', '.']).to_string();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return "received-file".to_string();
    }
    if cleaned.len() > MAX_FILENAME_BYTES {
        let ext = Path::new(&cleaned)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.is_empty() && e.len() + 1 <= 40)
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        if !ext.is_empty() && cleaned.ends_with(&ext) && cleaned.len() > ext.len() {
            let stem = &cleaned[..cleaned.len() - ext.len()];
            let stem_budget = MAX_FILENAME_BYTES.saturating_sub(ext.len());
            let truncated_stem = truncate_utf8_at_char_boundary(stem, stem_budget)
                .trim_end_matches([' ', '.']);
            if !truncated_stem.is_empty() {
                cleaned = format!("{truncated_stem}{ext}");
            } else {
                cleaned = truncate_utf8_at_char_boundary(&cleaned, MAX_FILENAME_BYTES).to_string();
            }
        } else {
            cleaned = truncate_utf8_at_char_boundary(&cleaned, MAX_FILENAME_BYTES)
                .trim_end_matches([' ', '.'])
                .to_string();
        }
        if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
            return "received-file".to_string();
        }
    }
    cleaned
}

fn verify_transfer_token(
    state_path: Option<&Path>,
    peer_fp: &str,
    device_id: &str,
    token: &str,
) -> bool {
    let Some(path) = state_path else {
        return false;
    };
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(data) = serde_json::from_str::<HostStateData>(&raw) else {
        return false;
    };
    data.devices.iter().any(|dev| {
        let fp_match = dev.fingerprint.eq_ignore_ascii_case(peer_fp)
            || dev.fingerprint.eq_ignore_ascii_case(device_id);
        fp_match
            && dev
                .transfer_token
                .as_deref()
                .is_some_and(|expected| !expected.is_empty() && constant_time_eq(expected.as_bytes(), token.as_bytes()))
    })
}

fn commit_unique_file(temp_path: &Path, dir: &Path, file_name: &str) -> io::Result<PathBuf> {
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("received-file");
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();

    for attempt in 0..1000u32 {
        let candidate_name = if attempt == 0 {
            file_name.to_string()
        } else {
            format!("{stem} ({}){ext}", attempt + 1)
        };
        let dest = dir.join(&candidate_name);
        if !dest.exists() {
            fs::rename(temp_path, &dest)?;
            return Ok(dest);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "unable to allocate unique destination file name",
    ))
}

fn is_symlink_path(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn validate_no_symlink_ancestors(path: &Path) -> Result<()> {
    for ancestor in path.ancestors() {
        if ancestor.parent().is_none() {
            break;
        }
        if ancestor.exists() && is_symlink_path(ancestor) {
            bail!("symlink component rejected in transfer target: {}", ancestor.display());
        }
    }
    Ok(())
}

fn validate_safe_rel_subpath(raw: &str) -> Result<PathBuf> {
    if raw.is_empty() || raw.len() > 512 || raw.chars().any(char::is_control) {
        bail!("invalid relative path in directory transfer");
    }
    // Normalize Windows backslashes from Windows/Android senders to Path components safely.
    let normalized = raw.replace('\\', "/");
    let p = Path::new(&normalized);
    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg
                    .to_str()
                    .ok_or_else(|| anyhow::anyhow!("invalid UTF-8 segment in directory transfer"))?;
                if s.is_empty()
                    || s == "."
                    || s == ".."
                    || s.ends_with(['.', ' '])
                    || s.chars().any(|c| {
                        matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
                            || c.is_control()
                    })
                {
                    bail!("invalid path segment in directory transfer");
                }
                clean.push(seg);
            }
            _ => bail!("disallowed path component in directory transfer"),
        }
    }
    if clean.as_os_str().is_empty() {
        bail!("empty relative path in directory transfer");
    }
    Ok(clean)
}

fn create_unique_dir(inbox_dir: &Path, dir_name: &str) -> Result<PathBuf> {
    let first = inbox_dir.join(dir_name);
    match fs::create_dir(&first) {
        Ok(()) => return Ok(first),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err.into()),
    }
    for idx in 2..=10_000u32 {
        let candidate = inbox_dir.join(format!("{dir_name} ({idx})"));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    }
    bail!("exhausted unique directory attempts in inbox");
}

fn ensure_safe_subdir(root: &Path, rel: &Path) -> Result<PathBuf> {
    validate_no_symlink_ancestors(root)?;
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp.as_os_str());
        match fs::create_dir(&cur) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err.into()),
        }
        if is_symlink_path(&cur) {
            bail!("symlink subdirectory rejected in directory transfer");
        }
    }
    Ok(cur)
}

fn unpack_directory_stream(temp_path: &Path, inbox_dir: &Path, dir_name: &str) -> Result<PathBuf> {
    validate_no_symlink_ancestors(inbox_dir)?;
    let mut f = File::open(temp_path)?;
    let archive_len = f.metadata()?.len();
    if archive_len < (ARCHIVE_MAGIC_DIR.len() as u64) + 1 {
        bail!("directory archive is truncated");
    }
    let mut magic = [0u8; 8];
    f.read_exact(&mut magic)?;
    if &magic != ARCHIVE_MAGIC_DIR {
        bail!("invalid directory archive magic (expected PIUTREE1)");
    }

    let safe_dir_name = sanitize_filename(dir_name);
    let target_root = create_unique_dir(inbox_dir, &safe_dir_name)?;
    let unpack_res: Result<()> = (|| {
        let mut seen_paths: HashSet<String> = HashSet::new();
        let mut entries = 0usize;
        let mut unpacked_bytes = (ARCHIVE_MAGIC_DIR.len() as u64) + 1;
        let mut tag_buf = [0u8; 1];
        let mut copy_buf = [0u8; 65536];
        loop {
            f.read_exact(&mut tag_buf)?;
            match tag_buf[0] {
                0 => {
                    let mut extra = [0u8; 1];
                    if f.read(&mut extra)? != 0 {
                        bail!("unexpected trailing bytes after PIUTREE1 end tag");
                    }
                    break;
                }
                1 | 2 => {
                    entries += 1;
                    if entries > 65_536 {
                        bail!("directory transfer exceeds maximum entry count");
                    }
                    let mut len_buf = [0u8; 2];
                    f.read_exact(&mut len_buf)?;
                    let path_len = u16::from_be_bytes(len_buf) as usize;
                    if path_len == 0 || path_len > 4096 {
                        bail!("invalid entry path length in directory transfer");
                    }
                    let mut path_bytes = vec![0u8; path_len];
                    f.read_exact(&mut path_bytes)?;
                    let rel_str = std::str::from_utf8(&path_bytes)?;
                    let rel = validate_safe_rel_subpath(rel_str)?;
                    let key = rel.to_string_lossy().to_string();
                    if !seen_paths.insert(key) {
                        bail!("duplicate entry path in directory transfer");
                    }
                    if tag_buf[0] == 1 {
                        ensure_safe_subdir(&target_root, &rel)?;
                    } else {
                        let mut size_buf = [0u8; 8];
                        f.read_exact(&mut size_buf)?;
                        let mut remaining = u64::from_be_bytes(size_buf);
                        unpacked_bytes = unpacked_bytes.saturating_add(remaining);
                        if unpacked_bytes > archive_len {
                            bail!("directory archive entry size exceeds archive length");
                        }
                        if let Some(rel_parent) = rel.parent().filter(|p| !p.as_os_str().is_empty()) {
                            ensure_safe_subdir(&target_root, rel_parent)?;
                        } else {
                            validate_no_symlink_ancestors(&target_root)?;
                        }
                        let dest_file = target_root.join(&rel);
                        let mut out = OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(&dest_file)?;
                        while remaining > 0 {
                            let to_read = (remaining as usize).min(copy_buf.len());
                            let n = f.read(&mut copy_buf[..to_read])?;
                            if n == 0 {
                                bail!("unexpected EOF inside directory archive file payload");
                            }
                            out.write_all(&copy_buf[..n])?;
                            remaining -= n as u64;
                        }
                        out.flush()?;
                    }
                }
                other => bail!("unknown PIUTREE1 record tag: {other}"),
            }
        }
        Ok(())
    })();

    if let Err(err) = unpack_res {
        let _ = fs::remove_dir_all(&target_root);
        return Err(err);
    }
    Ok(target_root)
}

fn collect_authorized_transfer_fingerprints(
    snapshot: &CompanionServerConfig,
    now: Instant,
) -> (Vec<String>, bool) {
    let active_session_fps = snapshot.active_session_authorized_fingerprints(now);
    let had_expired = active_session_fps.len() < snapshot.session_authorized_fingerprints.len();
    let mut paired_fps = snapshot.paired_fingerprints.clone();
    for fp in &active_session_fps {
        if !paired_fps
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(fp))
        {
            paired_fps.push(fp.clone());
        }
    }
    if let Some(ref state_path) = snapshot.host_state_path {
        for fp in load_paired_fingerprints_from_file(state_path)
            .into_iter()
            .flatten()
        {
            if !paired_fps
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&fp))
            {
                paired_fps.push(fp);
            }
        }
    }
    (paired_fps, had_expired)
}

fn handle_connection(
    stream: TcpStream,
    state: &Arc<RwLock<CompanionServerConfig>>,
    tls_config: Arc<ServerConfig>,
) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    stream.set_write_timeout(Some(Duration::from_secs(15)))?;
    let _ = stream.set_nodelay(true);

    let conn = ServerConnection::new(tls_config)?;
    let mut tls = StreamOwned::new(conn, stream);
    while tls.conn.is_handshaking() {
        tls.conn.complete_io(&mut tls.sock)?;
    }

    let snapshot = state
        .read()
        .map_err(|_| anyhow::anyhow!("state lock poisoned"))?
        .clone();
    let now = Instant::now();
    let (paired_fps, had_expired) = collect_authorized_transfer_fingerprints(&snapshot, now);
    if had_expired {
        if let Ok(mut guard) = state.write() {
            guard.prune_expired_session_fingerprints(now);
        }
    }
    let peer_fp = tls
        .conn
        .peer_certificates()
        .and_then(|certs| certs.first())
        .and_then(|cert| match_paired_client_cert(cert.as_ref(), &paired_fps))
        .ok_or_else(|| anyhow::anyhow!("untrusted file transfer TLS peer"))?;

    let mut header = [0u8; 22];
    tls.read_exact(&mut header)?;
    let (is_dir, is_v2) = match &header[0..8] {
        m if m == MAGIC_FILE_V1 => (false, false),
        m if m == MAGIC_FILE_V2 => (false, true),
        m if m == MAGIC_DIR_V1 || m == MAGIC_DIR_ALIAS => (true, false),
        m if m == MAGIC_DIR_V2 => (true, true),
        _ => {
            let _ = tls.write_all(&[0u8]);
            bail!("unsupported transfer magic");
        }
    };
    let device_len = u16::from_be_bytes([header[8], header[9]]) as usize;
    let token_len = u16::from_be_bytes([header[10], header[11]]) as usize;
    let name_len = u16::from_be_bytes([header[12], header[13]]) as usize;
    let size = i64::from_be_bytes(header[14..22].try_into()?);
    let max_bytes = if is_dir {
        MAX_DIRECTORY_BYTES
    } else {
        MAX_TRANSFER_BYTES
    };

    if !(8..=128).contains(&device_len)
        || !(32..=128).contains(&token_len)
        || !(1..=512).contains(&name_len)
        || size < 0
        || (size as u64) > max_bytes
    {
        let _ = tls.write_all(&[0u8]);
        bail!("invalid transfer header bounds");
    }

    let mut fields = vec![0u8; device_len + token_len + name_len];
    tls.read_exact(&mut fields)?;
    let device_id = std::str::from_utf8(&fields[0..device_len])?;
    let token = std::str::from_utf8(&fields[device_len..device_len + token_len])?;
    let raw_name = std::str::from_utf8(&fields[device_len + token_len..])?;

    let mut wants_desktop = false;
    if is_v2 {
        let mut ext_buf = [0u8; V2_EXTENSION_BYTES];
        tls.read_exact(&mut ext_buf)?;
        let drop_nx = f32::from_be_bytes(ext_buf[0..4].try_into()?);
        let drop_ny = f32::from_be_bytes(ext_buf[4..8].try_into()?);
        let flags = u32::from_be_bytes(ext_buf[8..12].try_into()?);
        wants_desktop = (flags & DROP_FLAG_RESOLVE_CURSOR_DIR) != 0
            && drop_nx.is_finite()
            && drop_ny.is_finite()
            && (0.0..=1.0).contains(&drop_nx)
            && (0.0..=1.0).contains(&drop_ny);
    }

    if !verify_transfer_token(
        snapshot.host_state_path.as_deref(),
        &peer_fp,
        device_id,
        token,
    ) {
        let _ = tls.write_all(&[0u8]);
        bail!("unauthorized file transfer token");
    }

    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let inbox_dir = home.join("Downloads").join("PiuLink");
    let desktop_dir = home.join("Desktop");
    let (target_dir, target_kind) = if wants_desktop && desktop_dir.is_dir() {
        (desktop_dir, "desktop")
    } else {
        fs::create_dir_all(&inbox_dir)?;
        (inbox_dir, "inbox")
    };

    let safe_name = sanitize_filename(raw_name);
    let temp_path = target_dir.join(format!(".piulink-{}.tmp", Uuid::new_v4().simple()));
    let write_res: Result<()> = (|| {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        let mut remaining = size as u64;
        let mut buf = [0u8; 65536];
        tls.sock.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut last_progress = Instant::now();
        while remaining > 0 {
            let to_read = (remaining as usize).min(buf.len());
            match tls.read(&mut buf[..to_read]) {
                Ok(0) => bail!("transfer interrupted before EOF"),
                Ok(n) => {
                    out.write_all(&buf[..n])?;
                    remaining -= n as u64;
                    last_progress = Instant::now();
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) && last_progress.elapsed() < Duration::from_secs(120) =>
                {
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
        }
        out.flush()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&temp_path);
        let _ = tls.write_all(&[0u8]);
        return Err(err);
    }

    let saved_path = if is_dir {
        match unpack_directory_stream(&temp_path, &target_dir, &safe_name) {
            Ok(dir_path) => {
                let _ = fs::remove_file(&temp_path);
                dir_path
            }
            Err(err) => {
                let _ = fs::remove_file(&temp_path);
                let _ = tls.write_all(&[0u8]);
                return Err(err);
            }
        }
    } else {
        match commit_unique_file(&temp_path, &target_dir, &safe_name) {
            Ok(p) => p,
            Err(err) => {
                let _ = fs::remove_file(&temp_path);
                let _ = tls.write_all(&[0u8]);
                return Err(err.into());
            }
        }
    };

    if is_v2 {
        let final_name = saved_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&safe_name)
            .to_string();
        let meta = TransferAckMetaV2 {
            resolved_dir: target_dir.to_string_lossy().into_owned(),
            target_kind: target_kind.to_string(),
            file_name: final_name,
        };
        let meta_bytes = serde_json::to_vec(&meta).unwrap_or_default();
        let meta_len = u16::try_from(meta_bytes.len()).unwrap_or(0);
        tls.write_all(&[1u8])?;
        tls.write_all(&meta_len.to_be_bytes())?;
        if meta_len > 0 {
            tls.write_all(&meta_bytes[..meta_len as usize])?;
        }
    } else {
        tls.write_all(&[1u8])?;
    }
    tls.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::SESSION_AUTHORIZED_FINGERPRINT_TTL;

    #[test]
    fn transfer_server_rejects_expired_session_fingerprints_and_accepts_active() {
        let t0 = Instant::now();
        let active_fp = "A".repeat(64);
        let expired_fp = "B".repeat(64);
        let paired_fp = "C".repeat(64);

        let mut cfg = CompanionServerConfig {
            paired_fingerprints: vec![paired_fp.clone()],
            ..Default::default()
        };
        cfg.insert_session_authorized_fingerprint(&expired_fp, t0);
        cfg.insert_session_authorized_fingerprint(&active_fp, t0 + Duration::from_secs(60));

        // At t0 + TTL, expired_fp has reached TTL and must be excluded while active_fp and paired_fp stay.
        let check_at = t0 + SESSION_AUTHORIZED_FINGERPRINT_TTL;
        let (fps, had_expired) = collect_authorized_transfer_fingerprints(&cfg, check_at);
        assert!(had_expired, "must report expired session fingerprints for pruning");
        assert!(fps.contains(&paired_fp));
        assert!(fps.contains(&active_fp));
        assert!(
            !fps.contains(&expired_fp),
            "expired session fingerprint must be rejected by transfer server"
        );
    }

    #[test]
    fn sanitize_filename_clamps_multibyte_utf8_over_200_bytes_without_panic_and_preserves_ext() {
        // Exact LIVE-CROSS-012 reproducer: 68 x '测' (204 UTF-8 bytes) + ".txt" = 208 bytes.
        let cjk_208 = format!("{}.txt", "测".repeat(68));
        assert_eq!(cjk_208.len(), 208);
        let safe = sanitize_filename(&cjk_208);
        assert!(safe.len() <= MAX_FILENAME_BYTES, "len={}", safe.len());
        assert!(safe.ends_with(".txt"), "expected .txt preserved, got: {safe}");
        assert!(safe.starts_with("测测测"));

        // Sweep every 1..=4 byte offset around 200 bytes with 3-byte CJK and 4-byte emoji.
        for prefix_ascii in 0..8 {
            let prefix = "a".repeat(prefix_ascii);
            let emoji_name = format!("{prefix}{}.tar.gz", "🚀".repeat(60));
            let s1 = sanitize_filename(&emoji_name);
            assert!(s1.len() <= MAX_FILENAME_BYTES);
            assert!(s1.ends_with(".gz"));

            let no_ext = format!("{prefix}{}", "中".repeat(80));
            let s2 = sanitize_filename(&no_ext);
            assert!(s2.len() <= MAX_FILENAME_BYTES);
            assert!(!s2.is_empty());
        }
    }

    #[test]
    fn unpack_directory_stream_extracts_piutree1_and_rejects_traversal() {
        let tmp_root = std::env::temp_dir().join(format!(
            "piulink_linux_ft_dir_test_{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&tmp_root).unwrap();
        let inbox = tmp_root.join("inbox");
        fs::create_dir_all(&inbox).unwrap();

        // Build valid PIUTREE1 archive with nested dir + UTF-8 file.
        let archive_path = tmp_root.join("valid.piutree");
        let mut archive = Vec::new();
        archive.extend_from_slice(ARCHIVE_MAGIC_DIR);
        // Tag 1: directory "docs/子目录"
        let sub_dir = "docs/子目录";
        archive.push(1u8);
        archive.extend_from_slice(&(sub_dir.len() as u16).to_be_bytes());
        archive.extend_from_slice(sub_dir.as_bytes());
        // Tag 2: file "docs/子目录/说明.txt"
        let rel_file = "docs/子目录/说明.txt";
        let content = b"hello directory transfer!";
        archive.push(2u8);
        archive.extend_from_slice(&(rel_file.len() as u16).to_be_bytes());
        archive.extend_from_slice(rel_file.as_bytes());
        archive.extend_from_slice(&(content.len() as u64).to_be_bytes());
        archive.extend_from_slice(content);
        // Tag 0: EOF
        archive.push(0u8);
        fs::write(&archive_path, &archive).unwrap();

        let out1 = unpack_directory_stream(&archive_path, &inbox, "测试文件夹").unwrap();
        assert_eq!(out1.file_name().unwrap().to_str().unwrap(), "测试文件夹");
        assert_eq!(
            fs::read(out1.join("docs").join("子目录").join("说明.txt")).unwrap(),
            content
        );

        // Collision creates "测试文件夹 (2)" without overwriting.
        let out2 = unpack_directory_stream(&archive_path, &inbox, "测试文件夹").unwrap();
        assert_eq!(out2.file_name().unwrap().to_str().unwrap(), "测试文件夹 (2)");

        // Malicious traversal "../evil.txt" is rejected and cleaned up.
        let bad_archive_path = tmp_root.join("bad.piutree");
        let mut bad = Vec::new();
        bad.extend_from_slice(ARCHIVE_MAGIC_DIR);
        let evil = "../evil.txt";
        bad.push(2u8);
        bad.extend_from_slice(&(evil.len() as u16).to_be_bytes());
        bad.extend_from_slice(evil.as_bytes());
        bad.extend_from_slice(&3u64.to_be_bytes());
        bad.extend_from_slice(b"bad");
        bad.push(0u8);
        fs::write(&bad_archive_path, &bad).unwrap();

        assert!(unpack_directory_stream(&bad_archive_path, &inbox, "bad_dir").is_err());
        assert!(!inbox.join("bad_dir").exists());
        assert!(!tmp_root.join("evil.txt").exists());

        let _ = fs::remove_dir_all(&tmp_root);
    }
}
