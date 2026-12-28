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
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use uuid::Uuid;

const MAGIC_FILE_V1: &[u8; 8] = b"PIULINK1";
const MAGIC_FILE_V2: &[u8; 8] = b"PIULINK2";
const V2_EXTENSION_BYTES: usize = 28;
const DROP_FLAG_RESOLVE_CURSOR_DIR: u32 = 1 << 0;
const MAX_TRANSFER_BYTES: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB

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
    if cleaned.len() > 200 {
        cleaned.truncate(200);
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
    let is_v2 = match &header[0..8] {
        m if m == MAGIC_FILE_V1 => false,
        m if m == MAGIC_FILE_V2 => true,
        _ => {
            let _ = tls.write_all(&[0u8]);
            bail!("unsupported transfer magic");
        }
    };
    let device_len = u16::from_be_bytes([header[8], header[9]]) as usize;
    let token_len = u16::from_be_bytes([header[10], header[11]]) as usize;
    let name_len = u16::from_be_bytes([header[12], header[13]]) as usize;
    let size = i64::from_be_bytes(header[14..22].try_into()?);

    if !(8..=128).contains(&device_len)
        || !(32..=128).contains(&token_len)
        || !(1..=512).contains(&name_len)
        || size < 0
        || (size as u64) > MAX_TRANSFER_BYTES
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

    let saved_path = match commit_unique_file(&temp_path, &target_dir, &safe_name) {
        Ok(p) => p,
        Err(err) => {
            let _ = fs::remove_file(&temp_path);
            let _ = tls.write_all(&[0u8]);
            return Err(err.into());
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
}
