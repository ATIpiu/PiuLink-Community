//! Pure-Rust PiuLink encrypted file transfer client (`PIULINK1` over mTLS port 48012).
//! Replaces Java `FileTransferClient` pairing + TLS file streaming.

use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use rustls::pki_types::ServerName;

use crate::android_app::identity::AndroidIdentity;

/// Stream a local file to a paired PiuLink host over mTLS `PIULINK1` protocol.
#[allow(clippy::too_many_arguments)]
pub fn send_file(
    host: &str,
    port: u16,
    server_cert_der: &[u8],
    identity: &AndroidIdentity,
    device_id: &str,
    token: &str,
    filename: &str,
    local_path: &str,
) -> Result<u64> {
    let device_bytes = device_id.as_bytes();
    let token_bytes = token.as_bytes();
    let name_bytes = filename.as_bytes();
    if name_bytes.is_empty()
        || name_bytes.len() > 512
        || device_bytes.len() < 8
        || device_bytes.len() > 128
        || token_bytes.len() < 32
        || token_bytes.len() > 128
    {
        bail!("invalid transfer header parameters");
    }

    let mut file = File::open(local_path).with_context(|| format!("open {local_path}"))?;
    let size = file.metadata()?.len();
    if size > 2_147_483_648 {
        bail!("file exceeds 2 GiB transfer limit");
    }

    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    if addrs.is_empty() {
        bail!("unable to resolve {host}:{port}");
    }
    let mut tcp = None;
    let mut last_err = None;
    for addr in &addrs {
        match TcpStream::connect_timeout(addr, Duration::from_secs(4)) {
            Ok(s) => {
                tcp = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let tcp = tcp.ok_or_else(|| {
        last_err
            .map(anyhow::Error::from)
            .unwrap_or_else(|| anyhow::anyhow!("unable to connect to {host}:{port}"))
    })?;
    tcp.set_read_timeout(Some(Duration::from_secs(180)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(120)))?;
    tcp.set_nodelay(true)?;

    let tls_cfg = identity.build_tls_config(Some(server_cert_der))?;
    let server_name = ServerName::try_from(host.to_string())
        .or_else(|_| ServerName::try_from("piulink.local".to_string()))
        .map_err(|e| anyhow::anyhow!("invalid server name: {e}"))?;
    let conn = rustls::ClientConnection::new(tls_cfg, server_name)?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);

    {
        let mut out = BufWriter::with_capacity(65_536, &mut tls);
        out.write_all(b"PIULINK1")?;
        out.write_all(&(device_bytes.len() as u16).to_be_bytes())?;
        out.write_all(&(token_bytes.len() as u16).to_be_bytes())?;
        out.write_all(&(name_bytes.len() as u16).to_be_bytes())?;
        out.write_all(&size.to_be_bytes())?;
        out.write_all(device_bytes)?;
        out.write_all(token_bytes)?;
        out.write_all(name_bytes)?;

        let mut buf = vec![0u8; 65_536];
        let mut remaining = size;
        while remaining > 0 {
            let to_read = (remaining as usize).min(buf.len());
            let n = file.read(&mut buf[..to_read])?;
            if n == 0 {
                bail!("unexpected EOF while reading {local_path}");
            }
            out.write_all(&buf[..n])?;
            remaining -= n as u64;
        }
        out.flush()?;
    }

    let mut ack = [0u8; 1];
    tls.read_exact(&mut ack)
        .context("host did not acknowledge saved file")?;
    if ack[0] != 1 {
        bail!("host rejected or failed to save file (ack={})", ack[0]);
    }
    Ok(size)
}
