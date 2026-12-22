//! Pure-Rust SSH client & device keypair generator using `russh`,
//! replacing Java `JSch` (`SshConnection.java` & `DeviceSshIdentity.java`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use base64::Engine;
use russh::keys::{
    key::PrivateKeyWithHashAlg, Algorithm, HashAlg, PrivateKey, PublicKeyOrCertificate,
};
use russh::{client, ChannelMsg};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

static SSH_RT: OnceLock<Runtime> = OnceLock::new();

fn runtime() -> &'static Runtime {
    SSH_RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("create tokio runtime for Android SSH")
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedSshKey {
    pub private_pem: String,
    pub public_openssh: String,
}

pub fn generate_ed25519_keypair(comment: &str) -> Result<GeneratedSshKey> {
    let mut seed = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut seed);
    let key = PrivateKey::from(russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&seed));
    let private_pem = key
        .to_openssh(russh::keys::ssh_key::LineEnding::LF)
        .map_err(|e| anyhow::anyhow!("encode OpenSSH private key: {e}"))?
        .to_string();
    let pub_key = key.public_key().to_openssh().map_err(|e| anyhow::anyhow!("{e}"))?;
    let public_openssh = if comment.trim().is_empty() {
        pub_key
    } else {
        format!("{pub_key} {}", comment.trim())
    };
    Ok(GeneratedSshKey {
        private_pem,
        public_openssh,
    })
}

pub fn public_key_from_private_pem(private_pem: &str, comment: &str) -> Result<String> {
    let key = PrivateKey::from_openssh(private_pem)
        .map_err(|e| anyhow::anyhow!("parse OpenSSH private key: {e}"))?;
    let pub_key = key.public_key().to_openssh().map_err(|e| anyhow::anyhow!("{e}"))?;
    if comment.trim().is_empty() {
        Ok(pub_key)
    } else {
        Ok(format!("{pub_key} {}", comment.trim()))
    }
}

struct ClientHandler {
    expected_host_key_b64: Option<String>,
    observed_host_key_b64: Arc<Mutex<Option<String>>>,
    observed_fingerprint: Arc<Mutex<Option<String>>>,
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> impl std::future::Future<Output = std::result::Result<bool, Self::Error>> + Send {
        let key_bytes = server_public_key
            .public_key()
            .to_bytes()
            .unwrap_or_default();
        let encoded = base64::engine::general_purpose::STANDARD.encode(&key_bytes);
        let digest = Sha256::digest(&key_bytes);
        let fp = format!(
            "SHA256:{}",
            base64::engine::general_purpose::STANDARD_NO_PAD.encode(digest)
        );
        if let Ok(mut g) = self.observed_host_key_b64.lock() {
            *g = Some(encoded.clone());
        }
        if let Ok(mut g) = self.observed_fingerprint.lock() {
            *g = Some(fp);
        }
        let accepted = match &self.expected_host_key_b64 {
            Some(expected) => expected == &encoded,
            None => true,
        };
        async move { Ok(accepted) }
    }
}

enum SshCommand {
    Send(Vec<u8>),
    Resize { cols: u32, rows: u32 },
    Close,
}

struct ActiveSshSession {
    cmd_tx: mpsc::UnboundedSender<SshCommand>,
    out_buf: Arc<Mutex<Vec<u8>>>,
    closed: Arc<Mutex<bool>>,
}

static SESSIONS: OnceLock<Mutex<HashMap<String, ActiveSshSession>>> = OnceLock::new();

fn sessions() -> &'static Mutex<HashMap<String, ActiveSshSession>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[allow(clippy::too_many_arguments)]
pub fn connect_shell(
    host: &str,
    port: u16,
    user: &str,
    private_pem: &str,
    expected_host_key_b64: Option<String>,
    cols: u32,
    rows: u32,
) -> Result<(String, Option<String>, Option<String>)> {
    let key = PrivateKey::from_openssh(private_pem)
        .map_err(|e| anyhow::anyhow!("decode SSH private key: {e}"))?;
    let observed_key = Arc::new(Mutex::new(None));
    let observed_fp = Arc::new(Mutex::new(None));

    let host_s = host.to_string();
    let user_s = user.to_string();
    let obs_key_clone = observed_key.clone();
    let obs_fp_clone = observed_fp.clone();

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<SshCommand>();
    let out_buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let closed: Arc<Mutex<bool>> = Arc::new(Mutex::new(false));

    let out_buf_clone = out_buf.clone();
    let closed_clone = closed.clone();

    runtime().block_on(async move {
        let config = Arc::new(client::Config {
            inactivity_timeout: Some(Duration::from_secs(60)),
            keepalive_interval: Some(Duration::from_secs(15)),
            keepalive_max: 3,
            ..Default::default()
        });
        let handler = ClientHandler {
            expected_host_key_b64,
            observed_host_key_b64: obs_key_clone,
            observed_fingerprint: obs_fp_clone,
        };
        let mut handle = tokio::time::timeout(
            Duration::from_secs(15),
            client::connect(config, (host_s.as_str(), port), handler),
        )
        .await
        .context("SSH connect timeout")??;

        let hash_alg = match key.algorithm() {
            Algorithm::Rsa { .. } => Some(HashAlg::Sha256),
            _ => None,
        };
        let auth_res = handle
            .authenticate_publickey(
                user_s,
                PrivateKeyWithHashAlg::new(Arc::new(key), hash_alg),
            )
            .await
            .context("SSH publickey auth failed")?;
        if !auth_res.success() {
            bail!("SSH public key authentication rejected");
        }

        let mut channel = handle.channel_open_session().await?;
        channel
            .request_pty(false, "xterm-256color", cols, rows, 0, 0, &[])
            .await?;
        channel.request_shell(false).await?;

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    Some(cmd) = cmd_rx.recv() => {
                        match cmd {
                            SshCommand::Send(bytes) => {
                                if channel.data(&bytes[..]).await.is_err() {
                                    break;
                                }
                            }
                            SshCommand::Resize { cols, rows } => {
                                let _ = channel.window_change(cols, rows, 0, 0).await;
                            }
                            SshCommand::Close => {
                                let _ = channel.eof().await;
                                break;
                            }
                        }
                    }
                    msg = channel.wait() => {
                        match msg {
                            Some(ChannelMsg::Data { data }) => {
                                if let Ok(mut buf) = out_buf_clone.lock() {
                                    const MAX_SSH_OUT_BUF: usize = 2 * 1024 * 1024;
                                    buf.extend_from_slice(&data);
                                    if buf.len() > MAX_SSH_OUT_BUF {
                                        let excess = buf.len() - MAX_SSH_OUT_BUF;
                                        buf.drain(..excess);
                                    }
                                }
                            }
                            Some(ChannelMsg::ExtendedData { data, .. }) => {
                                if let Ok(mut buf) = out_buf_clone.lock() {
                                    const MAX_SSH_OUT_BUF: usize = 2 * 1024 * 1024;
                                    buf.extend_from_slice(&data);
                                    if buf.len() > MAX_SSH_OUT_BUF {
                                        let excess = buf.len() - MAX_SSH_OUT_BUF;
                                        buf.drain(..excess);
                                    }
                                }
                            }
                            Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => {
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }
            let _ = handle
                .disconnect(russh::Disconnect::ByApplication, "", "en")
                .await;
            if let Ok(mut c) = closed_clone.lock() {
                *c = true;
            }
        });

        Ok::<(), anyhow::Error>(())
    })?;

    let session_id = uuid::Uuid::new_v4().to_string();
    let mut map = sessions().lock().unwrap_or_else(|e| e.into_inner());
    map.insert(
        session_id.clone(),
        ActiveSshSession {
            cmd_tx,
            out_buf,
            closed,
        },
    );

    let host_key = observed_key.lock().ok().and_then(|g| g.clone());
    let fingerprint = observed_fp.lock().ok().and_then(|g| g.clone());
    Ok((session_id, host_key, fingerprint))
}

pub fn send_input(session_id: &str, data: &[u8]) -> Result<()> {
    let map = sessions().lock().unwrap_or_else(|e| e.into_inner());
    let sess = map
        .get(session_id)
        .ok_or_else(|| anyhow::anyhow!("SSH session not found"))?;
    sess.cmd_tx
        .send(SshCommand::Send(data.to_vec()))
        .map_err(|_| anyhow::anyhow!("SSH session closed"))?;
    Ok(())
}

pub fn resize_pty(session_id: &str, cols: u32, rows: u32) -> Result<()> {
    let map = sessions().lock().unwrap_or_else(|e| e.into_inner());
    let sess = map
        .get(session_id)
        .ok_or_else(|| anyhow::anyhow!("SSH session not found"))?;
    let _ = sess.cmd_tx.send(SshCommand::Resize { cols, rows });
    Ok(())
}

pub fn poll_output(session_id: &str) -> Result<(Vec<u8>, bool)> {
    let map = sessions().lock().unwrap_or_else(|e| e.into_inner());
    let sess = map
        .get(session_id)
        .ok_or_else(|| anyhow::anyhow!("SSH session not found"))?;
    let mut out = Vec::new();
    if let Ok(mut buf) = sess.out_buf.lock() {
        std::mem::swap(&mut out, &mut *buf);
    }
    let is_closed = sess.closed.lock().map(|c| *c).unwrap_or(true);
    Ok((out, is_closed))
}

pub fn close_session(session_id: &str) {
    let mut map = sessions().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(sess) = map.remove(session_id) {
        let _ = sess.cmd_tx.send(SshCommand::Close);
    }
}
