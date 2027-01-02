//! Pure-Rust SSH client & device keypair generator using `russh`,
//! replacing Java `JSch` (`SshConnection.java` & `DeviceSshIdentity.java`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use base64::Engine;
use russh::keys::{
    key::PrivateKeyWithHashAlg, Algorithm, HashAlg, PrivateKey, PublicKeyOrCertificate,
};
use russh::{client, ChannelMsg};
use serde::Serialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, oneshot};

static SSH_RT: OnceLock<std::result::Result<Runtime, String>> = OnceLock::new();

fn runtime() -> Result<&'static Runtime> {
    let res = SSH_RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| format!("create tokio runtime for Android SSH: {e}"))
    });
    match res {
        Ok(rt) => Ok(rt),
        Err(msg) => bail!("{msg}"),
    }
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

struct TrustPromptChannel {
    ready_tx: Mutex<Option<oneshot::Sender<(String, String)>>>,
    decision_rx: Mutex<Option<oneshot::Receiver<bool>>>,
}

struct ClientHandler {
    expected_host_key_b64: Option<String>,
    observed_host_key_b64: Arc<Mutex<Option<String>>>,
    observed_fingerprint: Arc<Mutex<Option<String>>>,
    trust_prompt: Option<TrustPromptChannel>,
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
            *g = Some(fp.clone());
        }
        let expected = self.expected_host_key_b64.clone();
        let prompt = self.trust_prompt.take();
        async move {
            if let Some(expected_b64) = expected {
                let eq = encoded.len() == expected_b64.len()
                    && bool::from(encoded.as_bytes().ct_eq(expected_b64.as_bytes()));
                return Ok(eq);
            }
            let Some(prompt) = prompt else {
                // Never blindly accept an unpinned host key without interactive approval.
                return Ok(false);
            };
            let ready_tx = prompt.ready_tx.lock().ok().and_then(|mut g| g.take());
            let decision_rx = prompt.decision_rx.lock().ok().and_then(|mut g| g.take());
            let (Some(tx), Some(rx)) = (ready_tx, decision_rx) else {
                return Ok(false);
            };
            if tx.send((encoded, fp)).is_err() {
                return Ok(false);
            }
            match tokio::time::timeout(Duration::from_secs(100), rx).await {
                Ok(Ok(true)) => Ok(true),
                _ => Ok(false),
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase", tag = "status")]
pub enum SshConnectStep {
    #[serde(rename = "connected")]
    Connected {
        session_id: String,
        host_key_b64: Option<String>,
        fingerprint: Option<String>,
    },
    #[serde(rename = "needsTrust")]
    NeedsTrust {
        pending_id: String,
        host_key_b64: String,
        fingerprint: String,
    },
}

const PENDING_CONNECT_TTL: Duration = Duration::from_secs(120);
const MAX_PENDING_CONNECTS: usize = 32;

struct PendingSshConnect {
    created_at: Instant,
    decision_tx: oneshot::Sender<bool>,
    result_rx: oneshot::Receiver<Result<(String, Option<String>, Option<String>)>>,
}

static PENDING_CONNECTS: OnceLock<Mutex<HashMap<String, PendingSshConnect>>> = OnceLock::new();

fn pending_connects() -> &'static Mutex<HashMap<String, PendingSshConnect>> {
    PENDING_CONNECTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn prune_expired_pending_connects(map: &mut HashMap<String, PendingSshConnect>) {
    let now = Instant::now();
    map.retain(|_, pending| now.saturating_duration_since(pending.created_at) < PENDING_CONNECT_TTL);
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

async fn run_ssh_connect_task(
    host: String,
    port: u16,
    user: String,
    key: PrivateKey,
    expected_host_key_b64: Option<String>,
    trust_prompt: Option<TrustPromptChannel>,
    cols: u32,
    rows: u32,
    initial_command: Option<String>,
) -> Result<(String, Option<String>, Option<String>)> {
    let observed_key = Arc::new(Mutex::new(None));
    let observed_fp = Arc::new(Mutex::new(None));
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<SshCommand>();
    let out_buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let closed: Arc<Mutex<bool>> = Arc::new(Mutex::new(false));
    let out_buf_clone = out_buf.clone();
    let closed_clone = closed.clone();

    let config = Arc::new(client::Config {
        inactivity_timeout: Some(Duration::from_secs(60)),
        keepalive_interval: Some(Duration::from_secs(15)),
        keepalive_max: 3,
        ..Default::default()
    });
    let handler = ClientHandler {
        expected_host_key_b64,
        observed_host_key_b64: observed_key.clone(),
        observed_fingerprint: observed_fp.clone(),
        trust_prompt,
    };
    let mut handle = tokio::time::timeout(
        Duration::from_secs(120),
        client::connect(config, (host.as_str(), port), handler),
    )
    .await
    .context("SSH connect timeout")??;

    let hash_alg = match key.algorithm() {
        Algorithm::Rsa { .. } => Some(HashAlg::Sha256),
        _ => None,
    };
    let auth_res = handle
        .authenticate_publickey(
            user,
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
    if let Some(command) = initial_command {
        channel.exec(false, command).await?;
    } else {
        channel.request_shell(false).await?;
    }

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

#[allow(clippy::too_many_arguments)]
pub fn begin_connect_shell(
    host: &str,
    port: u16,
    user: &str,
    private_pem: &str,
    expected_host_key_b64: Option<String>,
    cols: u32,
    rows: u32,
) -> Result<SshConnectStep> {
    begin_connect_with_terminal(host, port, user, private_pem, expected_host_key_b64, cols, rows, None)
}

#[allow(clippy::too_many_arguments)]
pub fn begin_connect_with_terminal(
    host: &str,
    port: u16,
    user: &str,
    private_pem: &str,
    expected_host_key_b64: Option<String>,
    cols: u32,
    rows: u32,
    initial_command: Option<String>,
) -> Result<SshConnectStep> {
    let key = PrivateKey::from_openssh(private_pem)
        .map_err(|e| anyhow::anyhow!("decode SSH private key: {e}"))?;
    let rt = runtime()?;

    if let Some(expected) = expected_host_key_b64 {
        let (session_id, host_key_b64, fingerprint) = rt.block_on(async { tokio::time::timeout(
            Duration::from_secs(15),
            run_ssh_connect_task(
                host.to_string(),
                port,
                user.to_string(),
                key,
                Some(expected),
                None,
                cols,
                rows,
                initial_command,
            ),
        ).await })
        .context("SSH connect timeout")??;
        return Ok(SshConnectStep::Connected {
            session_id,
            host_key_b64,
            fingerprint,
        });
    }

    {
        let mut map = pending_connects()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        prune_expired_pending_connects(&mut map);
        if map.len() >= MAX_PENDING_CONNECTS {
            bail!("too many pending SSH host key confirmations");
        }
    }

    let (ready_tx, ready_rx) = oneshot::channel::<(String, String)>();
    let (decision_tx, decision_rx) = oneshot::channel::<bool>();
    let (result_tx, mut result_rx) =
        oneshot::channel::<Result<(String, Option<String>, Option<String>)>>();
    let trust_prompt = TrustPromptChannel {
        ready_tx: Mutex::new(Some(ready_tx)),
        decision_rx: Mutex::new(Some(decision_rx)),
    };

    let host_s = host.to_string();
    let user_s = user.to_string();
    rt.spawn(async move {
        let res = run_ssh_connect_task(
            host_s,
            port,
            user_s,
            key,
            None,
            Some(trust_prompt),
            cols,
            rows,
            initial_command,
        )
        .await;
        let _ = result_tx.send(res);
    });

    rt.block_on(async move {
        tokio::select! {
            ready = tokio::time::timeout(Duration::from_secs(15), ready_rx) => {
                let (host_key_b64, fingerprint) = ready
                    .context("SSH handshake timeout")?
                    .map_err(|_| anyhow::anyhow!("SSH handshake aborted before host key check"))?;
                let pending_id = uuid::Uuid::new_v4().to_string();
                {
                    let mut map = pending_connects()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    prune_expired_pending_connects(&mut map);
                    if map.len() >= MAX_PENDING_CONNECTS {
                        let _ = decision_tx.send(false);
                        bail!("too many pending SSH host key confirmations");
                    }
                    map.insert(
                        pending_id.clone(),
                        PendingSshConnect {
                            created_at: Instant::now(),
                            decision_tx,
                            result_rx,
                        },
                    );
                }
                Ok(SshConnectStep::NeedsTrust {
                    pending_id,
                    host_key_b64,
                    fingerprint,
                })
            }
            early = &mut result_rx => {
                match early {
                    Ok(Ok((session_id, host_key_b64, fingerprint))) => Ok(SshConnectStep::Connected {
                        session_id,
                        host_key_b64,
                        fingerprint,
                    }),
                    Ok(Err(e)) => Err(e),
                    Err(_) => bail!("SSH connect task exited unexpectedly"),
                }
            }
        }
    })
}

pub fn complete_connect_trust(
    pending_id: &str,
    accepted: bool,
) -> Result<(String, Option<String>, Option<String>)> {
    let pending = {
        let mut map = pending_connects()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        prune_expired_pending_connects(&mut map);
        map.remove(pending_id)
    }
    .ok_or_else(|| anyhow::anyhow!("pending SSH trust session not found"))?;
    let _ = pending.decision_tx.send(accepted);
    let rt = runtime()?;
    let res = rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(20), pending.result_rx).await
    })
    .context("SSH connect timeout after host key confirmation")?
    .map_err(|_| anyhow::anyhow!("SSH connect task terminated"))?;
    if !accepted {
        bail!("Host key rejected");
    }
    res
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
    let Some(expected) = expected_host_key_b64.filter(|s| !s.is_empty()) else {
        bail!("expected_host_key_b64 is required for non-interactive SSH connect");
    };
    match begin_connect_shell(host, port, user, private_pem, Some(expected), cols, rows)? {
        SshConnectStep::Connected {
            session_id,
            host_key_b64,
            fingerprint,
        } => Ok((session_id, host_key_b64, fingerprint)),
        SshConnectStep::NeedsTrust { .. } => bail!("unexpected trust prompt"),
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use russh::client::Handler;

    #[test]
    fn check_server_key_rejects_unpinned_without_prompt() {
        let pair = generate_ed25519_keypair("test").unwrap();
        let key = PrivateKey::from_openssh(&pair.private_pem).unwrap();
        let pub_cert = PublicKeyOrCertificate::PublicKey {
            key: key.public_key().clone(),
            hash_alg: None,
        };
        let mut handler = ClientHandler {
            expected_host_key_b64: None,
            observed_host_key_b64: Arc::new(Mutex::new(None)),
            observed_fingerprint: Arc::new(Mutex::new(None)),
            trust_prompt: None,
        };
        let rt = runtime().unwrap();
        let accepted = rt.block_on(handler.check_server_key(&pub_cert)).unwrap();
        assert!(!accepted);
        assert!(connect_shell("127.0.0.1", 22, "u", &pair.private_pem, None, 80, 24).is_err());
    }

    #[test]
    fn check_server_key_blocks_until_prompt_decision() {
        let pair = generate_ed25519_keypair("test").unwrap();
        let key = PrivateKey::from_openssh(&pair.private_pem).unwrap();
        let pub_cert = PublicKeyOrCertificate::PublicKey {
            key: key.public_key().clone(),
            hash_alg: None,
        };
        let (ready_tx, ready_rx) = oneshot::channel();
        let (decision_tx, decision_rx) = oneshot::channel();
        let mut handler = ClientHandler {
            expected_host_key_b64: None,
            observed_host_key_b64: Arc::new(Mutex::new(None)),
            observed_fingerprint: Arc::new(Mutex::new(None)),
            trust_prompt: Some(TrustPromptChannel {
                ready_tx: Mutex::new(Some(ready_tx)),
                decision_rx: Mutex::new(Some(decision_rx)),
            }),
        };
        let rt = runtime().unwrap();
        let accepted = rt.block_on(async move {
            let fut = handler.check_server_key(&pub_cert);
            let decision_task = tokio::spawn(async move {
                let (_b64, fp) = ready_rx.await.unwrap();
                assert!(fp.starts_with("SHA256:"));
                let _ = decision_tx.send(false);
            });
            let res = fut.await.unwrap();
            decision_task.await.unwrap();
            res
        });
        assert!(!accepted);
    }

    #[test]
    fn begin_connect_shell_rejects_when_pending_connects_at_capacity() {
        let pair = generate_ed25519_keypair("cap-test").unwrap();
        {
            let mut map = pending_connects()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.clear();
            let now = Instant::now();
            for i in 0..MAX_PENDING_CONNECTS {
                let (dtx, _drx) = oneshot::channel();
                let (_rtx, rrx) = oneshot::channel();
                map.insert(
                    format!("cap-{i}"),
                    PendingSshConnect {
                        created_at: now,
                        decision_tx: dtx,
                        result_rx: rrx,
                    },
                );
            }
        }
        let err = begin_connect_shell("127.0.0.1", 22, "u", &pair.private_pem, None, 80, 24)
            .expect_err("must reject when pending table is full");
        assert!(err.to_string().contains("too many pending SSH"));
        pending_connects()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}
