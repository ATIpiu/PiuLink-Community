use super::drop_target::{
    notify_shell_item_created, place_paths_on_clipboard_hdrop, resolve_drop_target,
    DropExtensionV2, DropTargetKind, ResolvedDropTarget, TransferAckMetaV2, V2_EXTENSION_BYTES,
};
use super::manager::{validate_local_inbox_path, validate_no_reparse_components, FileTransferManager};
use super::{
    TRANSFER_ARCHIVE_MAGIC_DIR, TRANSFER_MAGIC_DIR, TRANSFER_MAGIC_DIR_V2, TRANSFER_MAGIC_FILE,
    TRANSFER_MAGIC_FILE_V2,
};
use crate::access_authority::DeviceAccessAuthority;
use crate::tls_identity::{compute_cert_sha256_upper, HostTlsIdentity};
use anyhow::{bail, Result};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use uuid::Uuid;

/// Pure-Rust mTLS File Transfer server (port 48012), matching C# `FileTransferServer.cs`.
pub struct FileTransferTlsServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

const MAX_ACTIVE_TRANSFER_CONNECTIONS: usize = 16;

struct TransferConnectionSlotGuard(Arc<AtomicUsize>);

impl TransferConnectionSlotGuard {
    fn try_acquire(active: &Arc<AtomicUsize>) -> Option<Self> {
        active
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < MAX_ACTIVE_TRANSFER_CONNECTIONS).then_some(current + 1)
            })
            .ok()
            .map(|_| Self(active.clone()))
    }
}

impl Drop for TransferConnectionSlotGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl FileTransferTlsServer {
    pub fn start(
        bind_addr: SocketAddr,
        manager: FileTransferManager,
        authority: Arc<Mutex<DeviceAccessAuthority>>,
        identity: &HostTlsIdentity,
    ) -> Result<Self> {
        let tls_config = identity.build_server_config()?;
        let listener = crate::companion::bind_companion_listener(bind_addr)?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let active_connections = Arc::new(AtomicUsize::new(0));

        let thread = thread::spawn(move || {
            let mut accept_backoff = Duration::from_millis(50);
            let mut accept_error_streak: u32 = 0;
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        accept_backoff = Duration::from_millis(50);
                        accept_error_streak = 0;
                        let Some(slot_guard) =
                            TransferConnectionSlotGuard::try_acquire(&active_connections)
                        else {
                            drop(stream);
                            continue;
                        };
                        let mgr = manager.clone();
                        let auth = authority.clone();
                        let cfg = tls_config.clone();
                        let _ = thread::Builder::new()
                            .name("ft-tls-conn".to_string())
                            .spawn(move || {
                                let _slot = slot_guard;
                                let _ = handle_tls_transfer(stream, &mgr, &auth, cfg);
                            });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(e) if is_transient_accept_error(&e) => {
                        accept_error_streak = accept_error_streak.saturating_add(1);
                        if accept_error_streak == 1 || accept_error_streak % 20 == 0 {
                            eprintln!(
                                "[piulink-host] file transfer accept error (streak={accept_error_streak}, backoff={}ms): {e}",
                                accept_backoff.as_millis()
                            );
                        }
                        thread::sleep(accept_backoff);
                        accept_backoff = (accept_backoff * 2).min(Duration::from_secs(1));
                    }
                    Err(e) => {
                        eprintln!("[piulink-host] file transfer listener fatal accept error: {e}");
                        break;
                    }
                }
            }
        });

        Ok(Self {
            addr,
            stop,
            thread: Some(thread),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn is_transient_accept_error(err: &std::io::Error) -> bool {
    if matches!(
        err.kind(),
        std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::TimedOut
            | std::io::ErrorKind::InvalidInput
    ) {
        return true;
    }
    #[cfg(unix)]
    if let Some(code) = err.raw_os_error() {
        if matches!(code, 12 | 22 | 23 | 24 | 55 | 71 | 100 | 105) {
            return true;
        }
    }
    #[cfg(windows)]
    if let Some(code) = err.raw_os_error() {
        if matches!(
            code,
            10004 | 10022 | 10024 | 10035 | 10053 | 10054 | 10055 | 10060
        ) {
            return true;
        }
    }
    false
}

impl Drop for FileTransferTlsServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn is_reserved_windows_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && matches!(upper.as_bytes()[3], b'1'..=b'9'))
}

fn sanitize_transfer_filename(raw: &str) -> String {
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
    if is_reserved_windows_name(&cleaned) {
        cleaned.insert(0, '_');
    }
    // Truncate to at most 180 UTF-16 code units, preserving extension when possible.
    if cleaned.encode_utf16().count() > 180 {
        let ext = Path::new(&cleaned)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        let ext_units = ext.encode_utf16().count();
        let budget = 180usize.saturating_sub(ext_units);
        let stem = Path::new(&cleaned)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("file");
        let mut truncated = String::new();
        let mut used = 0usize;
        for ch in stem.chars() {
            let u = ch.len_utf16();
            if used + u > budget {
                break;
            }
            truncated.push(ch);
            used += u;
        }
        cleaned = format!("{truncated}{ext}");
    }
    cleaned
}

const MAX_DIRECTORY_BYTES: u64 = 16 * 1024 * 1024 * 1024;

#[cfg(windows)]
fn move_unique(old: &Path, new: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let old = wide(old);
    let new = wide(new);
    if unsafe { MoveFileExW(old.as_ptr(), new.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        let error = io::Error::last_os_error();
        if matches!(error.raw_os_error(), Some(80 | 183)) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, error));
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(not(windows))]
fn move_unique(old: &Path, new: &Path) -> io::Result<()> {
    fs::hard_link(old, new)?;
    fs::remove_file(old)
}

fn files_have_same_content(a: &Path, b: &Path) -> bool {
    let (Ok(meta_a), Ok(meta_b)) = (fs::metadata(a), fs::metadata(b)) else {
        return false;
    };
    if !meta_a.is_file() || !meta_b.is_file() || meta_a.len() != meta_b.len() {
        return false;
    }
    fn file_sha256(path: &Path) -> Option<[u8; 32]> {
        let mut f = fs::File::open(path).ok()?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = f.read(&mut buf).ok()?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Some(hasher.finalize().into())
    }
    matches!((file_sha256(a), file_sha256(b)), (Some(ha), Some(hb)) if ha == hb)
}

fn commit_unique_file(temp_path: &Path, inbox_dir: &Path, file_name: &str) -> Result<PathBuf> {
    let candidate = inbox_dir.join(file_name);
    match move_unique(temp_path, &candidate) {
        Ok(()) => return Ok(candidate),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            if files_have_same_content(temp_path, &candidate) {
                let _ = fs::remove_file(temp_path);
                return Ok(candidate);
            }
        }
        Err(err) => return Err(err.into()),
    }
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    for idx in 2..=10_000u32 {
        let name = if ext.is_empty() {
            format!("{stem} ({idx})")
        } else {
            format!("{stem} ({idx}).{ext}")
        };
        let next = inbox_dir.join(name);
        match move_unique(temp_path, &next) {
            Ok(()) => return Ok(next),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    }
    bail!("Exhausted unique filename attempts in inbox.");
}

fn is_peer_authorized_for_transfer(
    authority: &Arc<Mutex<DeviceAccessAuthority>>,
    manager: &FileTransferManager,
    peer_fp: &str,
) -> Result<(bool, super::FileTransferConfig)> {
    let (is_trusted_in_authority, is_known_in_authority) = {
        let mut guard = authority.lock().unwrap_or_else(|e| e.into_inner());
        guard.reload_from_disk();
        let dev = guard
            .devices()
            .iter()
            .find(|d| d.fingerprint.eq_ignore_ascii_case(peer_fp));
        (dev.is_some_and(|d| d.trusted), dev.is_some())
    };
    let cfg = manager.load_or_create()?;
    // A peer removed from DeviceAccessAuthority or with revoked trust must not retain
    // file-transfer access solely through a stale entry in file-transfer.json.
    let is_paired_in_transfer_mgr = is_known_in_authority
        && cfg.peers.iter().any(|p| {
            !p.certificate_fingerprint.is_empty()
                && p.certificate_fingerprint.eq_ignore_ascii_case(peer_fp)
                && !p.token.is_empty()
                && p.token.as_bytes().ct_eq(cfg.token.as_bytes()).unwrap_u8() == 1
        });
    Ok((is_trusted_in_authority || is_paired_in_transfer_mgr, cfg))
}

fn ensure_transfer_not_revoked(
    authority: &Arc<Mutex<DeviceAccessAuthority>>,
    manager: &FileTransferManager,
    peer_fp: &str,
    revocation_epoch: &AtomicU64,
    password_epoch: &AtomicU64,
    initial_revocation_epoch: u64,
    initial_password_epoch: u64,
) -> Result<()> {
    if password_epoch.load(Ordering::Acquire) != initial_password_epoch {
        bail!("File transfer aborted: host password changed.");
    }
    if revocation_epoch.load(Ordering::Acquire) != initial_revocation_epoch {
        let (authorized, _) = is_peer_authorized_for_transfer(authority, manager, peer_fp)?;
        if !authorized {
            bail!("File transfer aborted: peer access revoked.");
        }
    }
    Ok(())
}

fn prepare_inbox(inbox: &Path) -> Result<()> {
    validate_local_inbox_path(inbox)?;
    fs::create_dir_all(inbox)?;
    validate_no_reparse_components(inbox)
}

fn reject_transfer(writer: &mut impl Write) {
    let _ = writer.write_all(&[0]).and_then(|_| writer.flush());
}

fn handle_tls_transfer(
    stream: TcpStream,
    manager: &FileTransferManager,
    authority: &Arc<Mutex<DeviceAccessAuthority>>,
    tls_config: Arc<ServerConfig>,
) -> Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;

    let conn = ServerConnection::new(tls_config)?;
    let mut tls = StreamOwned::new(conn, stream);
    let handshake_deadline = Instant::now() + Duration::from_secs(10);
    while tls.conn.is_handshaking() {
        let Some(remaining) = handshake_deadline.checked_duration_since(Instant::now()) else {
            bail!("File transfer TLS handshake timed out.");
        };
        if remaining.is_zero() {
            bail!("File transfer TLS handshake timed out.");
        }
        tls.sock.set_read_timeout(Some(remaining))?;
        tls.sock.set_write_timeout(Some(remaining))?;
        tls.conn.complete_io(&mut tls.sock)?;
    }
    tls.sock.set_read_timeout(Some(Duration::from_secs(10)))?;
    tls.sock.set_write_timeout(Some(Duration::from_secs(10)))?;
    let Some(peer_cert) = tls.conn.peer_certificates().and_then(|c| c.first()) else {
        reject_transfer(&mut tls);
        return Ok(());
    };
    let peer_fp = compute_cert_sha256_upper(peer_cert);
    let (revocation_epoch, password_epoch) = {
        let guard = authority.lock().unwrap_or_else(|e| e.into_inner());
        (guard.revocation_epoch(), guard.password_epoch())
    };
    let initial_revocation_epoch = revocation_epoch.load(Ordering::Acquire);
    let initial_password_epoch = password_epoch.load(Ordering::Acquire);
    let (authorized, cfg) = is_peer_authorized_for_transfer(authority, manager, &peer_fp)?;
    if !authorized {
        reject_transfer(&mut tls);
        return Ok(());
    }

    let mut header = [0u8; 22];
    tls.read_exact(&mut header)?;
    let (is_dir, is_v2) = match &header[0..8] {
        m if m == TRANSFER_MAGIC_FILE => (false, false),
        m if m == TRANSFER_MAGIC_DIR => (true, false),
        m if m == TRANSFER_MAGIC_FILE_V2 => (false, true),
        m if m == TRANSFER_MAGIC_DIR_V2 => (true, true),
        _ => {
            reject_transfer(&mut tls);
            bail!("Invalid transfer protocol magic.");
        }
    };
    let device_len = u16::from_be_bytes([header[8], header[9]]) as usize;
    let token_len = u16::from_be_bytes([header[10], header[11]]) as usize;
    let name_len = u16::from_be_bytes([header[12], header[13]]) as usize;
    let size = i64::from_be_bytes(header[14..22].try_into()?);

    let cfg_max_bytes = cfg.max_file_size_mb.saturating_mul(1024 * 1024);
    let max_bytes = if cfg_max_bytes == 0 {
        MAX_DIRECTORY_BYTES
    } else if is_dir {
        cfg_max_bytes.min(MAX_DIRECTORY_BYTES)
    } else {
        cfg_max_bytes
    };
    if !(8..=128).contains(&device_len)
        || !(32..=128).contains(&token_len)
        || !(1..=512).contains(&name_len)
        || size < 0
        || (size as u64) > max_bytes
    {
        reject_transfer(&mut tls);
        bail!("Invalid transfer header bounds.");
    }

    let mut fields = vec![0u8; device_len + token_len + name_len];
    tls.read_exact(&mut fields)?;
    let _device_id = std::str::from_utf8(&fields[0..device_len])?;
    let token = &fields[device_len..device_len + token_len];
    let raw_name = std::str::from_utf8(&fields[device_len + token_len..])?;

    let v2_ext = if is_v2 {
        let mut ext_buf = [0u8; V2_EXTENSION_BYTES];
        tls.read_exact(&mut ext_buf)?;
        DropExtensionV2::decode(&ext_buf)
    } else {
        None
    };

    if token.ct_eq(cfg.token.as_bytes()).unwrap_u8() != 1 {
        reject_transfer(&mut tls);
        bail!("Unauthorized file transfer token.");
    }

    let inbox = PathBuf::from(&cfg.inbox_dir);
    if let Err(err) = prepare_inbox(&inbox) {
        reject_transfer(&mut tls);
        return Err(err);
    }

    let resolved = match v2_ext {
        Some(ref ext) => resolve_drop_target(ext, &inbox),
        None => ResolvedDropTarget {
            directory: inbox.clone(),
            kind: DropTargetKind::Inbox,
            set_clipboard: false,
        },
    };
    let target_dir = if resolved.directory != inbox {
        if validate_no_reparse_components(&resolved.directory).is_ok() && resolved.directory.is_dir()
        {
            resolved.directory.clone()
        } else {
            inbox.clone()
        }
    } else {
        inbox.clone()
    };

    let temp_path = target_dir.join(format!(".piulink-{}.tmp", Uuid::new_v4().simple()));
    let write_res: Result<()> = (|| {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        let mut remaining = size as u64;
        let mut buf = [0u8; 65536];
        // Poll with a short read timeout so mid-transfer revocation aborts promptly
        // even if the peer stalls, while preserving the 120s overall idle budget.
        tls.sock.set_read_timeout(Some(Duration::from_secs(1)))?;
        let mut last_progress = Instant::now();
        while remaining > 0 {
            ensure_transfer_not_revoked(
                authority,
                manager,
                &peer_fp,
                &revocation_epoch,
                &password_epoch,
                initial_revocation_epoch,
                initial_password_epoch,
            )?;
            let to_read = (remaining as usize).min(buf.len());
            match tls.read(&mut buf[..to_read]) {
                Ok(0) => bail!("Transfer interrupted before EOF."),
                Ok(n) => {
                    out.write_all(&buf[..n])?;
                    remaining -= n as u64;
                    last_progress = Instant::now();
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    if last_progress.elapsed() >= Duration::from_secs(120) {
                        return Err(err.into());
                    }
                    continue;
                }
                Err(err) => return Err(err.into()),
            }
        }
        ensure_transfer_not_revoked(
            authority,
            manager,
            &peer_fp,
            &revocation_epoch,
            &password_epoch,
            initial_revocation_epoch,
            initial_password_epoch,
        )?;
        out.flush()?;
        out.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&temp_path);
        reject_transfer(&mut tls);
        return Err(err);
    }

    let safe_name = sanitize_transfer_filename(raw_name);
    let saved_path = if is_dir {
        match unpack_directory_stream(&temp_path, &target_dir, &safe_name) {
            Ok(dir_path) => {
                let _ = fs::remove_file(&temp_path);
                dir_path
            }
            Err(err) => {
                let _ = fs::remove_file(&temp_path);
                reject_transfer(&mut tls);
                return Err(err);
            }
        }
    } else {
        match commit_unique_file(&temp_path, &target_dir, &safe_name) {
            Ok(file_path) => file_path,
            Err(err) => {
                let _ = fs::remove_file(&temp_path);
                reject_transfer(&mut tls);
                return Err(err);
            }
        }
    };

    notify_shell_item_created(&saved_path, is_dir);
    let clipboard_placed = if resolved.set_clipboard {
        place_paths_on_clipboard_hdrop(std::slice::from_ref(&saved_path))
    } else {
        false
    };

    if is_v2 {
        let final_kind = if target_dir == inbox && resolved.kind != DropTargetKind::Inbox {
            if clipboard_placed {
                DropTargetKind::InboxWithClipboard
            } else {
                DropTargetKind::Inbox
            }
        } else {
            resolved.kind
        };
        let final_name = saved_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&safe_name)
            .to_string();
        let meta = TransferAckMetaV2 {
            resolved_dir: target_dir.to_string_lossy().into_owned(),
            target_kind: final_kind.as_str().to_string(),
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
    tls.conn.send_close_notify();
    let _ = tls.flush();
    Ok(())
}

fn validate_safe_rel_subpath(raw: &str) -> Result<PathBuf> {
    if raw.is_empty() || raw.len() > 512 || raw.chars().any(char::is_control) {
        bail!("Invalid relative path in directory transfer.");
    }
    let p = Path::new(raw);
    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg
                    .to_str()
                    .ok_or_else(|| anyhow::anyhow!("Invalid UTF-8 segment in directory transfer."))?;
                if s.is_empty()
                    || s == "."
                    || s == ".."
                    || s.ends_with(['.', ' '])
                    || s.chars().any(|c| {
                        matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
                            || c.is_control()
                    })
                    || is_reserved_windows_name(s)
                {
                    bail!("Invalid path segment in directory transfer.");
                }
                clean.push(seg);
            }
            _ => bail!("Disallowed path component in directory transfer."),
        }
    }
    if clean.as_os_str().is_empty() {
        bail!("Empty relative path in directory transfer.");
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
    bail!("Exhausted unique directory attempts in inbox.");
}

fn ensure_safe_subdir_no_reparse(root: &Path, rel: &Path) -> Result<PathBuf> {
    validate_no_reparse_components(root)?;
    let mut cur = root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp.as_os_str());
        match fs::create_dir(&cur) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err.into()),
        }
        validate_no_reparse_components(&cur)?;
    }
    Ok(cur)
}

fn unpack_directory_stream(temp_path: &Path, inbox_dir: &Path, dir_name: &str) -> Result<PathBuf> {
    validate_no_reparse_components(inbox_dir)?;
    let mut f = File::open(temp_path)?;
    let archive_len = f.metadata()?.len();
    if archive_len < (TRANSFER_ARCHIVE_MAGIC_DIR.len() as u64) + 1 {
        bail!("Directory archive is truncated.");
    }
    let mut magic = [0u8; 8];
    f.read_exact(&mut magic)?;
    if &magic != TRANSFER_ARCHIVE_MAGIC_DIR {
        bail!("Invalid directory archive magic (expected PIUTREE1).");
    }

    let target_root = create_unique_dir(inbox_dir, dir_name)?;
    let unpack_res: Result<()> = (|| {
        use std::collections::HashSet;
        let mut seen_paths: HashSet<String> = HashSet::new();
        let mut entries = 0usize;
        let mut unpacked_bytes = (TRANSFER_ARCHIVE_MAGIC_DIR.len() as u64) + 1;
        let mut tag_buf = [0u8; 1];
        loop {
            f.read_exact(&mut tag_buf)?;
            match tag_buf[0] {
                0 => {
                    let mut extra = [0u8; 1];
                    if f.read(&mut extra)? != 0 {
                        bail!("Unexpected trailing bytes after PIUTREE1 end tag.");
                    }
                    break;
                }
                1 | 2 => {
                    entries += 1;
                    if entries > 65_536 {
                        bail!("Directory transfer exceeds maximum entry count.");
                    }
                    let mut len_buf = [0u8; 2];
                    f.read_exact(&mut len_buf)?;
                    let path_len = u16::from_be_bytes(len_buf) as usize;
                    if path_len == 0 || path_len > 4096 {
                        bail!("Invalid entry path length in directory transfer.");
                    }
                    let mut path_bytes = vec![0u8; path_len];
                    f.read_exact(&mut path_bytes)?;
                    let rel_str = std::str::from_utf8(&path_bytes)?;
                    let rel = validate_safe_rel_subpath(rel_str)?;
                    let key = rel.to_string_lossy().to_ascii_lowercase();
                    if !seen_paths.insert(key) {
                        bail!("Duplicate entry path in directory transfer.");
                    }
                    if tag_buf[0] == 1 {
                        ensure_safe_subdir_no_reparse(&target_root, &rel)?;
                    } else {
                        let mut size_buf = [0u8; 8];
                        f.read_exact(&mut size_buf)?;
                        let mut remaining = u64::from_be_bytes(size_buf);
                        unpacked_bytes = unpacked_bytes.saturating_add(remaining);
                        if unpacked_bytes > archive_len {
                            bail!("Directory archive entry size exceeds archive length.");
                        }
                        if let Some(rel_parent) = rel.parent().filter(|p| !p.as_os_str().is_empty()) {
                            ensure_safe_subdir_no_reparse(&target_root, rel_parent)?;
                        } else {
                            validate_no_reparse_components(&target_root)?;
                        }
                        let dest = target_root.join(&rel);
                        let mut opts = OpenOptions::new();
                        opts.write(true).create_new(true);
                        let mut out = opts.open(&dest)?;
                        validate_no_reparse_components(&dest)?;
                        let mut buf = [0u8; 65536];
                        while remaining > 0 {
                            let chunk = (remaining as usize).min(buf.len());
                            f.read_exact(&mut buf[..chunk])?;
                            out.write_all(&buf[..chunk])?;
                            remaining -= chunk as u64;
                        }
                        out.flush()?;
                    }
                }
                _ => bail!("Invalid record tag in PIUTREE1 directory archive."),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inbox_failure_has_explicit_rejection_byte() {
        let path = std::env::temp_dir().join(format!("piulink-inbox-{}", Uuid::new_v4()));
        fs::write(&path, b"occupied").unwrap();
        let result = prepare_inbox(&path);
        fs::remove_file(&path).unwrap();
        assert!(result.is_err());
        let mut reply = Vec::new();
        reject_transfer(&mut reply);
        assert_eq!(reply, [0]);
    }

    #[test]
    fn validate_safe_rel_subpath_rejects_reserved_names_and_invalid_windows_chars() {
        // Valid nested paths
        assert!(validate_safe_rel_subpath("folder/sub/file.txt").is_ok());
        assert!(validate_safe_rel_subpath("docs/report_2026.pdf").is_ok());
        assert!(validate_safe_rel_subpath("console.txt").is_ok());
        assert!(validate_safe_rel_subpath("com10/file.txt").is_ok());

        // Windows reserved device names (with and without extension, nested, mixed case)
        for bad in [
            "CON",
            "con",
            "PRN.txt",
            "AUX.log",
            "NUL",
            "nul.dat",
            "sub/CON",
            "sub/com1.txt",
            "sub/COM9/file.txt",
            "LPT1",
            "lpt9.bak",
            "sub/CON .txt",
        ] {
            assert!(
                validate_safe_rel_subpath(bad).is_err(),
                "expected reserved Windows name to be rejected: {bad:?}"
            );
        }

        // Invalid Windows filename characters and trailing dots/spaces
        for bad in [
            "sub/a<b.txt",
            "sub/a>b.txt",
            "sub/stream:ads.txt",
            "sub/a\"b.txt",
            "sub/a|b.txt",
            "sub/a?b.txt",
            "sub/a*b.txt",
            "sub/trailing.",
            "sub/trailing ",
            "trailing./file.txt",
            "trailing /file.txt",
        ] {
            assert!(
                validate_safe_rel_subpath(bad).is_err(),
                "expected invalid Windows path segment to be rejected: {bad:?}"
            );
        }
    }

    #[test]
    fn mid_transfer_revocation_aborts_active_transfer_on_trust_revoke_remove_and_password_change() {
        let dir = std::env::temp_dir().join(format!("piulink-ft-revoke-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let auth_path = dir.join("device-access.json");
        let ft_path = dir.join("file-transfer.json");
        let staging_dir = dir.join("staging");

        let mut auth = DeviceAccessAuthority::open(auth_path).unwrap();
        let peer_fp = "AABBCCDD00112233445566778899AABBCCDDEEFF00112233445566778899AABB";
        auth.register_device(peer_fp, "TestPhone", true).unwrap();
        let mgr = FileTransferManager::new(ft_path, staging_dir);
        let cfg = mgr.load_or_create().unwrap();
        mgr.register_paired_peer(
            "dev-1".to_string(),
            "TestPhone".to_string(),
            "127.0.0.1".to_string(),
            None,
            peer_fp.to_string(),
            cfg.token.clone(),
        )
        .unwrap();

        let authority = Arc::new(Mutex::new(auth));
        let (rev_epoch, pwd_epoch) = {
            let g = authority.lock().unwrap();
            (g.revocation_epoch(), g.password_epoch())
        };

        // 1. Initially authorized
        let init_rev = rev_epoch.load(Ordering::Acquire);
        let init_pwd = pwd_epoch.load(Ordering::Acquire);
        assert!(is_peer_authorized_for_transfer(&authority, &mgr, peer_fp).unwrap().0);
        assert!(ensure_transfer_not_revoked(
            &authority, &mgr, peer_fp, &rev_epoch, &pwd_epoch, init_rev, init_pwd
        )
        .is_ok());

        // 2. Revoking trust immediately invalidates the active transfer AND prunes file-transfer peer
        authority.lock().unwrap().trust_device(peer_fp, false).unwrap();
        let err = ensure_transfer_not_revoked(
            &authority, &mgr, peer_fp, &rev_epoch, &pwd_epoch, init_rev, init_pwd
        )
        .unwrap_err();
        assert!(err.to_string().contains("revoked"));
        assert!(!is_peer_authorized_for_transfer(&authority, &mgr, peer_fp).unwrap().0);

        // 3. Re-trust, snapshot epochs, then remove_device -> immediately aborts
        authority.lock().unwrap().trust_device(peer_fp, true).unwrap();
        let init_rev2 = rev_epoch.load(Ordering::Acquire);
        let init_pwd2 = pwd_epoch.load(Ordering::Acquire);
        assert!(is_peer_authorized_for_transfer(&authority, &mgr, peer_fp).unwrap().0);
        authority.lock().unwrap().remove_device(peer_fp).unwrap();
        let err2 = ensure_transfer_not_revoked(
            &authority, &mgr, peer_fp, &rev_epoch, &pwd_epoch, init_rev2, init_pwd2
        )
        .unwrap_err();
        assert!(err2.to_string().contains("revoked"));

        // 4. Re-register as trusted, snapshot epochs, then change host password -> immediately aborts
        authority
            .lock()
            .unwrap()
            .register_device(peer_fp, "TestPhone", true)
            .unwrap();
        let init_rev3 = rev_epoch.load(Ordering::Acquire);
        let init_pwd3 = pwd_epoch.load(Ordering::Acquire);
        authority
            .lock()
            .unwrap()
            .set_password_local("NewStrongPass123!")
            .unwrap();
        let err3 = ensure_transfer_not_revoked(
            &authority, &mgr, peer_fp, &rev_epoch, &pwd_epoch, init_rev3, init_pwd3
        )
        .unwrap_err();
        assert!(err3.to_string().contains("password changed"));
        let _ = fs::remove_dir_all(&dir);
    }
}
