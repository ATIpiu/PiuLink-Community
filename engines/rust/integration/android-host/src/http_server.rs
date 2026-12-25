use crate::codec_support::CodecSupport;
use crate::identity::parse_single_cert_der;
use crate::rtsp_stream::bind_tcp_reusable;
use crate::types::HostEvent;
use crate::wire_pairing::Pair;
use crate::HostState;
use anyhow::{ensure, Context, Result};
use rand::{rngs::OsRng, RngCore};
use rsa::pkcs1v15::{Signature as RsaSignature, SigningKey, VerifyingKey};
use rsa::pkcs8::DecodePublicKey;
use rsa::signature::{SignatureEncoding, Signer, Verifier};
use rsa::RsaPublicKey;
use rustls::{ServerConnection, StreamOwned};
use serde_json::json;
use sha2::Sha256;
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use x509_parser::parse_x509_certificate;

const MAX_HTTP_WORKERS: usize = 32;
const MAX_PAIRING_SESSIONS: usize = 16;

type Query = HashMap<String, String>;

struct WorkerSlot(Arc<AtomicUsize>);

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_worker(counter: &Arc<AtomicUsize>, limit: usize) -> Option<WorkerSlot> {
    let mut cur = counter.load(Ordering::Acquire);
    loop {
        if cur >= limit {
            return None;
        }
        match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(WorkerSlot(Arc::clone(counter))),
            Err(next) => cur = next,
        }
    }
}

struct PairingSession {
    pair: Pair,
    client_cert_pem: String,
    client_cert_sig: Vec<u8>,
    client_pub_key: RsaPublicKey,
    client_name: String,
    created_at: Instant,
}

#[derive(Default)]
pub struct PairingStore {
    sessions: Mutex<HashMap<String, PairingSession>>,
}

impl PairingStore {
    fn prune_expired(map: &mut HashMap<String, PairingSession>) {
        let now = Instant::now();
        map.retain(|_, s| now.duration_since(s.created_at) < Duration::from_secs(120));
    }
}

pub fn spawn_http_servers(
    http_port: u16,
    https_port: u16,
    state: Arc<HostState>,
) -> Result<Vec<JoinHandle<()>>> {
    let http_listener = bind_tcp_reusable(http_port)?;
    http_listener.set_nonblocking(true)?;

    let https_listener = bind_tcp_reusable(https_port)?;
    https_listener.set_nonblocking(true)?;

    let pairing_store = Arc::new(PairingStore::default());
    let active_workers = Arc::new(AtomicUsize::new(0));
    let tls_config = state.identity.build_mtls_server_config()?;

    let mut handles = Vec::with_capacity(2);

    // HTTP accept thread
    {
        let st = Arc::clone(&state);
        let ps = Arc::clone(&pairing_store);
        let workers = Arc::clone(&active_workers);
        handles.push(
            thread::Builder::new()
                .name("piulink-android-http".into())
                .spawn(move || {
                    accept_loop(http_listener, st, ps, workers, None);
                })?,
        );
    }

    // HTTPS mTLS accept thread
    {
        let st = Arc::clone(&state);
        let ps = Arc::clone(&pairing_store);
        let workers = Arc::clone(&active_workers);
        handles.push(
            thread::Builder::new()
                .name("piulink-android-https".into())
                .spawn(move || {
                    accept_loop(https_listener, st, ps, workers, Some(tls_config));
                })?,
        );
    }

    Ok(handles)
}

fn accept_loop(
    listener: TcpListener,
    state: Arc<HostState>,
    pairing: Arc<PairingStore>,
    active_workers: Arc<AtomicUsize>,
    tls_config: Option<Arc<rustls::ServerConfig>>,
) {
    while !state.stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((socket, _peer)) => {
                let Some(slot) = try_acquire_worker(&active_workers, MAX_HTTP_WORKERS) else {
                    drop(socket);
                    continue;
                };
                let st = Arc::clone(&state);
                let ps = Arc::clone(&pairing);
                let tls = tls_config.clone();
                let _ = thread::Builder::new()
                    .name("piulink-android-http-conn".into())
                    .spawn(move || {
                        let _slot = slot;
                        let _ = serve_socket(socket, &st, &ps, tls);
                    });
            }
            Err(err) if err.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                if state.stop.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

fn serve_socket(
    mut socket: TcpStream,
    state: &HostState,
    pairing: &PairingStore,
    tls_config: Option<Arc<rustls::ServerConfig>>,
) -> Result<()> {
    let _ = socket.set_nonblocking(false);
    let _ = socket.set_nodelay(true);
    let _ = socket.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = socket.set_write_timeout(Some(Duration::from_secs(10)));
    let peer = socket.peer_addr()?;
    let local = socket.local_addr()?;

    if let Some(cfg) = tls_config {
        let mut conn = ServerConnection::new(cfg)?;
        while conn.is_handshaking() {
            let (rd, wr) = conn.complete_io(&mut socket)?;
            if rd == 0 && wr == 0 && conn.is_handshaking() {
                anyhow::bail!("TLS handshake EOF");
            }
        }
        let cert_der = conn
            .peer_certificates()
            .and_then(|c| c.first())
            .context("missing client certificate")?
            .as_ref()
            .to_vec();
        ensure!(
            state.identity.is_cert_paired(&cert_der),
            "client certificate is not paired"
        );
        let mut tls_stream = StreamOwned::new(conn, socket);
        handle_http_request(&mut tls_stream, peer, local, Some(&cert_der), state, pairing)?;
        tls_stream.conn.send_close_notify();
        let _ = tls_stream.flush();
        let _ = tls_stream.sock.shutdown(Shutdown::Write);
    } else {
        handle_http_request(&mut socket, peer, local, None, state, pairing)?;
        let _ = socket.shutdown(Shutdown::Write);
    }
    Ok(())
}

fn parse_query(uri: &str) -> (&str, Query) {
    let (path, raw_q) = uri.split_once('?').unwrap_or((uri, ""));
    let q = form_urlencoded::parse(raw_q.as_bytes())
        .into_owned()
        .collect::<HashMap<_, _>>();
    (path, q)
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn parse_session_key(q: &Query) -> Option<([u8; 16], u32)> {
    let mut key = [0u8; 16];
    hex::decode_to_slice(q.get("rikey")?, &mut key).ok()?;
    let id = q.get("rikeyid")?.parse::<i64>().ok()?;
    (i64::from(i32::MIN)..=i64::from(u32::MAX))
        .contains(&id)
        .then_some((key, id as u32))
}

fn parse_mode(mode: Option<&str>, fallback: (u32, u32, u32)) -> (u32, u32, u32) {
    let Some(raw) = mode else {
        return fallback;
    };
    let parts: Vec<&str> = raw.split('x').collect();
    if parts.len() == 3 {
        if let (Ok(w), Ok(h), Ok(fps)) = (
            parts[0].parse::<u32>(),
            parts[1].parse::<u32>(),
            parts[2].parse::<u32>(),
        ) {
            if w >= 64 && h >= 64 && fps >= 1 {
                return (w, h, fps);
            }
        }
    }
    fallback
}

fn build_server_info_xml(state: &HostState, local_ip: IpAddr, authenticated: bool) -> String {
    let busy = state.rtsp_manager.is_session_active();
    let current_game = if busy { 1 } else { 0 };
    let server_state = if busy {
        "SUNSHINE_SERVER_BUSY"
    } else {
        "SUNSHINE_SERVER_FREE"
    };
    let pair_status = i32::from(authenticated);
    let http_port = state.config.base_port;
    let https_port = http_port.saturating_sub(5);
    let companion_port = state.companion_port;
    let hevc_mode = i32::from(state.hevc_supported.load(Ordering::Acquire));
    let codecs = CodecSupport {
        hevc: hevc_mode,
        av1: 0,
        yuv444: [false; 3],
        yuv444_10: [false; 3],
        invalidate: false,
    };
    let (w, h, hz) = *state.screen.read().unwrap();
    format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>",
            "<root status_code=\"200\">",
            "<hostname>{}</hostname>",
            "<appversion>7.1.431.-1</appversion>",
            "<GfeVersion>3.23.0.74</GfeVersion>",
            "<uniqueid>{}</uniqueid>",
            "<HttpsPort>{}</HttpsPort>",
            "<ExternalPort>{}</ExternalPort>",
            "<MaxLumaPixelsHEVC>{}</MaxLumaPixelsHEVC>",
            "<mac>00:00:00:00:00:00</mac>",
            "<LocalIP>{}</LocalIP>",
            "<piulink_control>1</piulink_control>",
            "<PiuLinkHostOs>android</PiuLinkHostOs>",
            "<PiuLinkCompanionPort>{}</PiuLinkCompanionPort>",
            "<ServerCodecModeSupport>{}</ServerCodecModeSupport>",
            "<PairStatus>{}</PairStatus>",
            "<currentgame>{}</currentgame>",
            "<state>{}</state>",
            "<SupportedDisplayMode><DisplayMode><Width>{}</Width><Height>{}</Height><RefreshRate>{}</RefreshRate></DisplayMode></SupportedDisplayMode>",
            "</root>"
        ),
        escape_xml(&state.config.device_name),
        escape_xml(&state.identity.unique_id),
        https_port,
        http_port,
        codecs.max_hevc_luma(),
        local_ip,
        companion_port,
        codecs.flags(),
        pair_status,
        current_game,
        server_state,
        w,
        h,
        hz,
    )
}

fn handle_pair_request(
    q: &Query,
    authenticated: bool,
    state: &HostState,
    pairing: &PairingStore,
) -> (u16, String) {
    let phrase = q.get("phrase").map(String::as_str);

    // Stage 5 (mTLS verification)
    if phrase == Some("pairchallenge") {
        return if authenticated {
            (
                200,
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><paired>1</paired></root>".into(),
            )
        } else {
            (
                403,
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"403\"><paired>0</paired></root>".into(),
            )
        };
    }

    let unique_id = q.get("uniqueid").cloned().unwrap_or_default();
    if unique_id.is_empty() {
        return (
            200,
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><paired>0</paired></root>".into(),
        );
    }

    // Stage 1: getservercert
    if phrase == Some("getservercert") {
        let Some(salt_hex) = q.get("salt") else {
            return pair_failed();
        };
        let Some(clientcert_hex) = q.get("clientcert") else {
            return pair_failed();
        };
        let mut salt = [0u8; 16];
        if hex::decode_to_slice(salt_hex, &mut salt).is_err() {
            return pair_failed();
        }
        let Ok(client_cert_bytes) = hex::decode(clientcert_hex) else {
            return pair_failed();
        };
        let Ok(client_cert_pem) = String::from_utf8(client_cert_bytes) else {
            return pair_failed();
        };
        let Ok(client_cert_der) = parse_single_cert_der(client_cert_pem.as_bytes()) else {
            return pair_failed();
        };
        let Ok((_, x509)) = parse_x509_certificate(client_cert_der.as_ref()) else {
            return pair_failed();
        };
        let client_cert_sig = x509.signature_value.data.to_vec();
        let Ok(client_pub_key) = RsaPublicKey::from_public_key_der(x509.tbs_certificate.subject_pki.raw) else {
            return pair_failed();
        };

        let client_name = q
            .get("devicename")
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| format!("Client-{}", &unique_id[..unique_id.len().min(8)]));

        // Wait for Android UI to provide the 4-digit PIN via submit_pin(pin).
        let Some(pin) = state
            .pin_gate
            .request_pin(&client_name, &unique_id, state)
        else {
            return pair_failed();
        };

        let mut pair = Pair::default();
        if !pair.begin(&salt, pin.as_bytes()) {
            return pair_failed();
        }

        {
            let mut map = pairing.sessions.lock().unwrap();
            PairingStore::prune_expired(&mut map);
            if map.len() >= MAX_PAIRING_SESSIONS && !map.contains_key(&unique_id) {
                return pair_failed();
            }
            map.insert(
                unique_id,
                PairingSession {
                    pair,
                    client_cert_pem,
                    client_cert_sig,
                    client_pub_key,
                    client_name,
                    created_at: Instant::now(),
                },
            );
        }

        let plaincert = hex::encode_upper(&state.identity.cert_pem);
        return (
            200,
            format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><paired>1</paired><plaincert>{plaincert}</plaincert></root>"
            ),
        );
    }

    // Stage 2: clientchallenge
    if let Some(challenge_hex) = q.get("clientchallenge") {
        let mut challenge = [0u8; 16];
        if hex::decode_to_slice(challenge_hex, &mut challenge).is_err() {
            return pair_failed();
        }
        let mut random = [0u8; 32];
        OsRng.fill_bytes(&mut random);
        let mut map = pairing.sessions.lock().unwrap();
        let Some(sess) = map.get_mut(&unique_id) else {
            return pair_failed();
        };
        let Some(resp) = sess
            .pair
            .respond(&challenge, &state.identity.cert_signature, &random)
        else {
            map.remove(&unique_id);
            return pair_failed();
        };
        let resp_hex = hex::encode_upper(resp);
        return (
            200,
            format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><paired>1</paired><challengeresponse>{resp_hex}</challengeresponse></root>"
            ),
        );
    }

    // Stage 3: serverchallengeresp
    if let Some(proof_hex) = q.get("serverchallengeresp") {
        let mut proof = [0u8; 32];
        if hex::decode_to_slice(proof_hex, &mut proof).is_err() {
            return pair_failed();
        }
        let mut map = pairing.sessions.lock().unwrap();
        let Some(sess) = map.get_mut(&unique_id) else {
            return pair_failed();
        };
        let Some(server_secret) = sess.pair.receive_proof(&proof) else {
            map.remove(&unique_id);
            return pair_failed();
        };
        let signing_key = SigningKey::<Sha256>::new(state.identity.signing_key.clone());
        let sig = signing_key.sign(&server_secret);
        let sig_bytes = sig.to_bytes();
        let mut combined = Vec::with_capacity(16 + sig_bytes.len());
        combined.extend_from_slice(&server_secret);
        combined.extend_from_slice(&sig_bytes);
        let secret_hex = hex::encode_upper(combined);
        return (
            200,
            format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><paired>1</paired><pairingsecret>{secret_hex}</pairingsecret></root>"
            ),
        );
    }

    // Stage 4: clientpairingsecret
    if let Some(client_secret_hex) = q.get("clientpairingsecret") {
        let Ok(raw) = hex::decode(client_secret_hex) else {
            return pair_failed();
        };
        if raw.len() <= 16 {
            return pair_failed();
        }
        let mut client_secret = [0u8; 16];
        client_secret.copy_from_slice(&raw[..16]);
        let client_sig_bytes = &raw[16..];

        let mut map = pairing.sessions.lock().unwrap();
        let Some(mut sess) = map.remove(&unique_id) else {
            return pair_failed();
        };

        let verifying_key = VerifyingKey::<Sha256>::new(sess.client_pub_key.clone());
        let sig_valid = RsaSignature::try_from(client_sig_bytes)
            .ok()
            .is_some_and(|sig| verifying_key.verify(&client_secret, &sig).is_ok());

        if sess
            .pair
            .finish(&sess.client_cert_sig, &client_secret, sig_valid)
        {
            if state
                .identity
                .add_peer(&sess.client_cert_pem, &sess.client_name)
                .is_ok()
            {
                return (
                    200,
                    "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><paired>1</paired></root>".into(),
                );
            }
        }
        return pair_failed();
    }

    pair_failed()
}

fn pair_failed() -> (u16, String) {
    (
        200,
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><paired>0</paired></root>".into(),
    )
}

fn handle_http_request<S: Read + Write>(
    stream: &mut S,
    peer: SocketAddr,
    local: SocketAddr,
    owner_der: Option<&[u8]>,
    state: &HostState,
    pairing: &PairingStore,
) -> Result<()> {
    let mut buf = [0u8; 16384];
    let mut used = 0usize;
    let deadline = Instant::now() + Duration::from_secs(10);
    let header_end = loop {
        ensure!(Instant::now() < deadline, "HTTP header read timed out");
        let n = stream.read(&mut buf[used..])?;
        if n == 0 {
            return Ok(());
        }
        used += n;
        if let Some(pos) = buf[..used].windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        ensure!(used < buf.len(), "HTTP header too large");
    };

    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut req = httparse::Request::new(&mut headers);
    let httparse::Status::Complete(_) = req.parse(&buf[..header_end])? else {
        return write_response(
            stream,
            400,
            "application/xml; charset=utf-8",
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"400\"/>",
        );
    };

    let method = req.method.unwrap_or("GET");
    let uri = req.path.unwrap_or("/");
    let (path, q) = parse_query(uri);

    let mut content_length = 0usize;
    for h in req.headers.iter() {
        if h.name.eq_ignore_ascii_case("Content-Length") {
            if let Ok(s) = std::str::from_utf8(h.value) {
                content_length = s.trim().parse::<usize>().unwrap_or(0);
            }
        }
    }

    let mut body = Vec::new();
    if content_length > 0 && content_length <= 65536 {
        let already = &buf[header_end..used];
        let take_now = already.len().min(content_length);
        body.extend_from_slice(&already[..take_now]);
        if body.len() < content_length {
            let start = body.len();
            body.resize(content_length, 0);
            stream.read_exact(&mut body[start..])?;
        }
    }

    let authenticated = owner_der.is_some_and(|der| state.identity.is_cert_paired(der));

    // Clipboard JSON endpoints (HTTPS mTLS)
    if path == "/v1/clipboard" {
        if !authenticated {
            return write_response(
                stream,
                403,
                "application/json; charset=utf-8",
                r#"{"error":"forbidden"}"#,
            );
        }
        return match method {
            "GET" => {
                let (text, seq) = state.clipboard.lock().unwrap().clone();
                let payload = json!({ "text": text, "sequence": seq }).to_string();
                write_response(stream, 200, "application/json; charset=utf-8", &payload)
            }
            "POST" => {
                let text = if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&body) {
                    v.get("text")
                        .and_then(|t| t.as_str())
                        .unwrap_or_default()
                        .to_owned()
                } else {
                    String::from_utf8_lossy(&body).to_string()
                };
                let seq = {
                    let mut clip = state.clipboard.lock().unwrap();
                    clip.0 = text.clone();
                    clip.1 = clip.1.wrapping_add(1);
                    clip.1
                };
                state.push_event(HostEvent::ClipboardText { text });
                let payload = json!({ "ok": true, "sequence": seq }).to_string();
                write_response(stream, 200, "application/json; charset=utf-8", &payload)
            }
            _ => write_response(
                stream,
                405,
                "application/json; charset=utf-8",
                r#"{"error":"method_not_allowed"}"#,
            ),
        };
    }

    let (code, xml) = match path {
        "/serverinfo" => (200, build_server_info_xml(state, local.ip(), authenticated)),
        "/pair" => handle_pair_request(&q, authenticated, state, pairing),
        "/unpair" if authenticated => {
            if let Some(der) = owner_der {
                let _ = state.identity.remove_peer_by_cert(der);
            }
            (
                200,
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"/>".into(),
            )
        }
        "/unpair" => (
            403,
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"403\"/>".into(),
        ),
        "/applist" if authenticated => (
            200,
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><App><IsHdrSupported>0</IsHdrSupported><AppTitle>Phone Screen</AppTitle><ID>1</ID></App><App><IsHdrSupported>0</IsHdrSupported><AppTitle>Desktop</AppTitle><ID>2</ID></App></root>".into(),
        ),
        "/launch" | "/resume" if authenticated => {
            if let Some((ri_key, ri_key_id)) = parse_session_key(&q) {
                let fallback = *state.screen.read().unwrap();
                let (w, h, fps) = parse_mode(q.get("mode").map(String::as_str), fallback);
                let peer_name = owner_der
                    .and_then(|der| state.identity.peer_name_for_cert(der))
                    .unwrap_or_else(|| "Paired Client".to_owned());

                state.rtsp_manager.prepare_session(
                    ri_key,
                    ri_key_id,
                    peer.ip(),
                    peer_name,
                    w,
                    h,
                    fps,
                );

                let rtsp_port = state.rtsp_manager.rtsp_port();
                let field = if path == "/resume" {
                    "resume"
                } else {
                    "gamesession"
                };
                let host_ip = local.ip();
                (
                    200,
                    format!(
                        "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><sessionUrl0>rtspenc://{host_ip}:{rtsp_port}</sessionUrl0><{field}>1</{field}></root>"
                    ),
                )
            } else {
                (
                    400,
                    "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"400\" status_message=\"invalid session key\"/>".into(),
                )
            }
        }
        "/cancel" if authenticated => {
            state.rtsp_manager.cancel_session();
            state.push_event(HostEvent::StopCapture);
            (
                200,
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><cancel>1</cancel></root>".into(),
            )
        }
        "/applist" | "/launch" | "/resume" | "/cancel" => (
            403,
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"403\"/>".into(),
        ),
        _ => (
            404,
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"404\"/>".into(),
        ),
    };

    write_response(stream, code, "application/xml; charset=utf-8", &xml)
}

fn write_response<S: Write>(
    stream: &mut S,
    code: u16,
    content_type: &str,
    body: &str,
) -> Result<()> {
    let reason = match code {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    let response = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()?;
    Ok(())
}
