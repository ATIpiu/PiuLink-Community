use super::manager::{validate_local_inbox_path, validate_no_reparse_components, FileTransferManager};
use super::{TRANSFER_MAGIC_DIR, TRANSFER_MAGIC_FILE};
use crate::access_authority::DeviceAccessAuthority;
use crate::tls_identity::{compute_cert_sha256_upper, HostTlsIdentity};
use anyhow::{bail, Result};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use subtle::ConstantTimeEq;
use uuid::Uuid;

/// Pure-Rust mTLS File Transfer server (port 48012), matching C# `FileTransferServer.cs`.
pub struct FileTransferTlsServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FileTransferTlsServer {
    pub fn start(
        bind_addr: SocketAddr,
        manager: FileTransferManager,
        authority: Arc<Mutex<DeviceAccessAuthority>>,
        identity: &HostTlsIdentity,
    ) -> Result<Self> {
        let tls_config = identity.build_server_config()?;
        let listener = TcpListener::bind(bind_addr)?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();

        let thread = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        let mgr = manager.clone();
                        let auth = authority.clone();
                        let cfg = tls_config.clone();
                        let _ = thread::Builder::new()
                            .name("ft-tls-conn".to_string())
                            .spawn(move || {
                                let _ = handle_tls_transfer(stream, &mgr, &auth, cfg);
                            });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(e) if is_transient_accept_error(&e) => {
                        thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => break,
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

fn sanitize_transfer_filename(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("received-file")
        .trim();
    let cleaned: String = base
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
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "received-file".to_string()
    } else {
        cleaned
    }
}

fn commit_unique_file(temp_path: &Path, inbox_dir: &Path, file_name: &str) -> Result<PathBuf> {
    let candidate = inbox_dir.join(file_name);
    if !candidate.exists() {
        fs::rename(temp_path, &candidate)?;
        return Ok(candidate);
    }
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    for idx in 1..=9999u32 {
        let name = if ext.is_empty() {
            format!("{stem} ({idx})")
        } else {
            format!("{stem} ({idx}).{ext}")
        };
        let next = inbox_dir.join(name);
        if !next.exists() {
            fs::rename(temp_path, &next)?;
            return Ok(next);
        }
    }
    bail!("Exhausted unique filename attempts in inbox.");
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
    while tls.conn.is_handshaking() {
        tls.conn.complete_io(&mut tls.sock)?;
    }
    let Some(peer_cert) = tls.conn.peer_certificates().and_then(|c| c.first()) else {
        let _ = tls.write_all(&[0u8]);
        return Ok(());
    };
    let peer_fp = compute_cert_sha256_upper(peer_cert);
    let is_paired = {
        let mut guard = authority.lock().unwrap_or_else(|e| e.into_inner());
        guard.reload_from_disk();
        guard
            .devices()
            .iter()
            .any(|d| d.trusted && d.fingerprint.eq_ignore_ascii_case(&peer_fp))
    };
    if !is_paired {
        let _ = tls.write_all(&[0u8]);
        return Ok(());
    }

    let mut header = [0u8; 22];
    tls.read_exact(&mut header)?;
    let is_dir = &header[0..8] == TRANSFER_MAGIC_DIR;
    if !is_dir && &header[0..8] != TRANSFER_MAGIC_FILE {
        let _ = tls.write_all(&[0u8]);
        bail!("Invalid transfer protocol magic.");
    }
    let device_len = u16::from_be_bytes([header[8], header[9]]) as usize;
    let token_len = u16::from_be_bytes([header[10], header[11]]) as usize;
    let name_len = u16::from_be_bytes([header[12], header[13]]) as usize;
    let size = i64::from_be_bytes(header[14..22].try_into()?);

    let cfg = manager.load_or_create()?;
    let max_bytes = cfg.max_file_size_mb.saturating_mul(1024 * 1024);
    if !(8..=128).contains(&device_len)
        || !(32..=128).contains(&token_len)
        || !(1..=512).contains(&name_len)
        || size < 0
        || (size as u64) > max_bytes
    {
        let _ = tls.write_all(&[0u8]);
        bail!("Invalid transfer header bounds.");
    }

    let mut fields = vec![0u8; device_len + token_len + name_len];
    tls.read_exact(&mut fields)?;
    let _device_id = std::str::from_utf8(&fields[0..device_len])?;
    let token = &fields[device_len..device_len + token_len];
    let raw_name = std::str::from_utf8(&fields[device_len + token_len..])?;

    if token.ct_eq(cfg.token.as_bytes()).unwrap_u8() != 1 {
        let _ = tls.write_all(&[0u8]);
        bail!("Unauthorized file transfer token.");
    }

    let inbox = PathBuf::from(&cfg.inbox_dir);
    validate_local_inbox_path(&inbox)?;
    fs::create_dir_all(&inbox)?;

    let temp_path = inbox.join(format!(".piulink-{}.tmp", Uuid::new_v4().simple()));
    let write_res: Result<()> = (|| {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        let mut remaining = size as u64;
        let mut buf = [0u8; 65536];
        tls.sock.set_read_timeout(Some(Duration::from_secs(120)))?;
        while remaining > 0 {
            let to_read = (remaining as usize).min(buf.len());
            let n = tls.read(&mut buf[..to_read])?;
            if n == 0 {
                bail!("Transfer interrupted before EOF.");
            }
            out.write_all(&buf[..n])?;
            remaining -= n as u64;
        }
        out.flush()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&temp_path);
        let _ = tls.write_all(&[0u8]);
        return Err(err);
    }

    let safe_name = sanitize_transfer_filename(raw_name);
    if is_dir {
        if let Err(err) = unpack_directory_stream(&temp_path, &inbox, &safe_name) {
            let _ = fs::remove_file(&temp_path);
            let _ = tls.write_all(&[0u8]);
            return Err(err);
        }
        let _ = fs::remove_file(&temp_path);
    } else if let Err(err) = commit_unique_file(&temp_path, &inbox, &safe_name) {
        let _ = fs::remove_file(&temp_path);
        let _ = tls.write_all(&[0u8]);
        return Err(err);
    }

    tls.write_all(&[1u8])?;
    tls.flush()?;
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
                let s = seg.to_str().unwrap_or("");
                if s.is_empty() || s == "." || s == ".." {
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

fn unpack_directory_stream(temp_path: &Path, inbox_dir: &Path, dir_name: &str) -> Result<PathBuf> {
    let mut f = File::open(temp_path)?;
    let mut count_buf = [0u8; 4];
    f.read_exact(&mut count_buf)?;
    let count = u32::from_be_bytes(count_buf);
    if count > 10_000 {
        bail!("Directory transfer exceeds maximum file count.");
    }

    let mut target_root = inbox_dir.join(dir_name);
    if target_root.exists() {
        for idx in 1..=9999u32 {
            let candidate = inbox_dir.join(format!("{dir_name} ({idx})"));
            if !candidate.exists() {
                target_root = candidate;
                break;
            }
        }
    }
    fs::create_dir_all(&target_root)?;

    for _ in 0..count {
        let mut len_buf = [0u8; 2];
        f.read_exact(&mut len_buf)?;
        let path_len = u16::from_be_bytes(len_buf) as usize;
        if path_len == 0 || path_len > 512 {
            bail!("Invalid entry path length in directory transfer.");
        }
        let mut path_bytes = vec![0u8; path_len];
        f.read_exact(&mut path_bytes)?;
        let rel_str = std::str::from_utf8(&path_bytes)?;
        let rel = validate_safe_rel_subpath(rel_str)?;

        let mut size_buf = [0u8; 8];
        f.read_exact(&mut size_buf)?;
        let mut remaining = u64::from_be_bytes(size_buf);

        let dest = target_root.join(&rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
            validate_no_reparse_components(parent)?;
        }
        let mut out = OpenOptions::new().write(true).create_new(true).open(&dest)?;
        let mut buf = [0u8; 65536];
        while remaining > 0 {
            let chunk = (remaining as usize).min(buf.len());
            f.read_exact(&mut buf[..chunk])?;
            out.write_all(&buf[..chunk])?;
            remaining -= chunk as u64;
        }
        out.flush()?;
    }
    Ok(target_root)
}
