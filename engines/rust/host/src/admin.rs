use crate::{identity::certificate, Host};
use anyhow::{ensure, Context, Result};
use base64ct::{Base64, Encoding};
use rustls::{ServerConnection, StreamOwned};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{IpAddr, TcpListener},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

struct Permit {
    id: String,
    owner: [u8; 32],
    address: IpAddr,
    expires: Instant,
}
struct DisplayLease {
    output: Option<String>,
    id: String,
    owner: [u8; 32],
    mode: String,
    ready: bool,
    expires: Instant,
}

#[derive(Default)]
struct Grants {
    permit: Option<Permit>,
    display: Option<DisplayLease>,
}
#[derive(Default)]
pub struct Gate(Mutex<Grants>);

impl Gate {
    fn arm(&self, id: &str, owner: [u8; 32], address: IpAddr) -> Result<()> {
        ensure!(
            id.len() == 36 && uuid::Uuid::parse_str(id).is_ok() && !address.is_unspecified(),
            "invalid launch binding"
        );
        self.0.lock().unwrap().permit = Some(Permit {
            id: id.into(),
            owner,
            address,
            expires: Instant::now() + Duration::from_secs(45),
        });
        Ok(())
    }
    fn revoke(&self, owner: Option<[u8; 32]>) {
        let mut grants = self.0.lock().unwrap();
        if grants
            .permit
            .as_ref()
            .is_some_and(|p| owner.is_none_or(|o| p.owner == o))
        {
            grants.permit = None;
        }
    }
    fn prepare(&self, obj: &Value, busy: impl FnOnce() -> bool) -> Result<()> {
        let id = obj["requestId"]
            .as_str()
            .context("missing display request ID")?;
        let owner = digest(obj["owner"].as_str().context("missing owner")?)?;
        ensure!(
            id.len() == 36 && uuid::Uuid::parse_str(id).is_ok(),
            "invalid display request ID"
        );
        let mut grants = self.0.lock().unwrap();
        ensure!(!busy(), "stream active");
        let now = Instant::now();
        if grants.display.as_ref().is_some_and(|l| l.expires <= now) {
            grants.display = None;
        }
        let same = grants
            .display
            .as_ref()
            .is_some_and(|l| l.id == id && l.owner == owner);
        match obj["action"].as_str().unwrap_or("") {
            "abort" => {
                if same {
                    grants.display = None;
                }
                return Ok(());
            }
            "" => {}
            _ => anyhow::bail!("unsupported display action"),
        }
        ensure!(
            grants.display.is_none() || same,
            "another display session owns the desktop"
        );
        let output = obj["output"].as_str().filter(|s| !s.is_empty());
        if let Some(id) = output {
            ensure!(
                obj["ready"] == true && id.len() <= 64,
                "invalid capture selection"
            );
            crate::display::output_index(id)?;
        }
        let mode = obj["mode"].as_str().unwrap_or("");
        ensure!(mode.len() <= 48, "invalid display mode");
        let ready = obj["ready"]
            .as_bool()
            .context("missing display readiness")?;
        let expires = grants
            .display
            .as_ref()
            .filter(|_| ready && same)
            .map_or(now + Duration::from_secs(45), |l| l.expires);
        grants.display = Some(DisplayLease {
            output: output.map(str::to_owned),
            id: id.into(),
            owner,
            mode: mode.into(),
            ready,
            expires,
        });
        Ok(())
    }
    pub fn launch<T>(
        &self,
        id: Option<&String>,
        cert: &[u8],
        address: IpAddr,
        mode: Option<&String>,
        start: impl FnOnce(Option<String>) -> T,
    ) -> Option<T> {
        let mut grants = self.0.lock().unwrap();
        let owner = <[u8; 32]>::from(Sha256::digest(cert));
        let now = Instant::now();
        let permitted = grants.permit.as_ref().is_some_and(|p| {
            Some(&p.id) == id && p.address == address && p.expires > now && p.owner == owner
        });
        let prepared = grants.display.as_ref().is_some_and(|l| {
            Some(&l.id) == id
                && l.owner == owner
                && l.ready
                && l.expires > now
                && (l.mode.is_empty() || Some(&l.mode) == mode)
        });
        if !permitted || !prepared {
            return None;
        }
        grants.permit = None;
        let output = grants.display.take()?.output;
        Some(start(output))
    }
}

fn digest(s: &str) -> Result<[u8; 32]> {
    let mut result = [0; 32];
    hex::decode_to_slice(s, &mut result)?;
    Ok(result)
}
fn authenticated(header: &str, state: &Value) -> bool {
    let Some(token) = header.strip_prefix("Basic ") else {
        return false;
    };
    let Ok(raw) = Base64::decode_vec(token) else {
        return false;
    };
    let raw = Zeroizing::new(raw);
    let Some((user, pass)) = std::str::from_utf8(&raw)
        .ok()
        .and_then(|s| s.split_once(':'))
    else {
        return false;
    };
    let (Some(name), Some(salt), Some(hash)) = (
        state["username"].as_str(),
        state["salt"].as_str(),
        state["password"].as_str(),
    ) else {
        return false;
    };
    if name.is_empty() || pass.is_empty() || salt.is_empty() || !name.eq_ignore_ascii_case(user) {
        return false;
    }
    let Ok(expected) = digest(hash) else {
        return false;
    };
    // Sunshine's stored Hex<SHA256> uses reverse byte order.
    let mut computed = Sha256::new()
        .chain_update(pass.as_bytes())
        .chain_update(salt.as_bytes())
        .finalize();
    computed.reverse();
    bool::from(computed.as_slice().ct_eq(&expected))
}

const LIMIT: usize = 12288;
fn line<R: BufRead>(input: &mut R, left: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(left as u64).read_until(b'\n', &mut bytes)?;
    ensure!(bytes.ends_with(b"\r\n"), "incomplete HTTP line");
    Ok(bytes)
}
fn read_body<R: BufRead>(
    input: &mut R,
    length: Option<&str>,
    encoding: Option<&str>,
) -> Result<Vec<u8>> {
    if let Some(length) = length {
        ensure!(encoding.is_none(), "conflicting framing");
        let n = length.parse::<usize>()?;
        ensure!(n <= LIMIT, "oversized request");
        let mut body = vec![0; n];
        input.read_exact(&mut body)?;
        return Ok(body);
    }
    ensure!(
        encoding.is_some_and(|v| v.eq_ignore_ascii_case("chunked")),
        "missing body length"
    );
    let mut body = Vec::new();
    let mut remaining = LIMIT * 2;
    loop {
        let header = line(input, remaining.min(96))?;
        remaining -= header.len();
        let n = usize::from_str_radix(std::str::from_utf8(&header[..header.len() - 2])?, 16)?;
        ensure!(n <= LIMIT - body.len(), "oversized request");
        if n == 0 {
            ensure!(line(input, 2)? == b"\r\n", "unexpected trailers");
            return Ok(body);
        }
        let start = body.len();
        body.resize(start + n, 0);
        input.read_exact(&mut body[start..])?;
        ensure!(line(input, 2)? == b"\r\n", "invalid chunk");
    }
}
fn handle<R: BufRead>(host: &Host, r: &mut R) -> Result<(u16, Value)> {
    let mut data = Zeroizing::new(Vec::new());
    loop {
        let next = line(r, 16384 - data.len())?;
        data.extend_from_slice(&next);
        if next == b"\r\n" {
            break;
        }
    }
    let mut headers = [httparse::EMPTY_HEADER; 40];
    let mut req = httparse::Request::new(&mut headers);
    ensure!(req.parse(&data)?.is_complete(), "incomplete headers");
    let field = |name: &str| -> Result<Option<&str>> {
        let mut matches = req
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(name));
        let first = matches.next();
        ensure!(matches.next().is_none(), "duplicate header");
        Ok(first
            .map(|h| std::str::from_utf8(h.value))
            .transpose()?
            .map(str::trim))
    };
    let state = host.identity.state()?;
    if !authenticated(field("Authorization")?.unwrap_or(""), &state) {
        return Ok((401, json!({"status":false})));
    }
    if req.method == Some("GET") {
        return Ok(match req.path {
            Some("/api/piulink/state") => {
                let (busy, playing) = host.sessions.status();
                (
                    200,
                    json!({"activeStreams":u8::from(playing),"currentApplicationId":if busy{crate::session::desktop_id()}else{0},
                    "perSessionCaptureOutput":true,"liveDisplayInventory":true,"displays":crate::display::active_displays()}),
                )
            }
            Some("/api/config") => (
                200,
                json!({"encoder":"software","capture":"ddx","port":host.port,"sunshine_name":host.name}),
            ),
            Some("/api/apps") => (200, json!({"apps":[{"name":"Desktop"}]})),
            Some("/api/clients/list") => {
                let devices: Vec<_> = state["root"]["named_devices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|d| json!({"uuid":d["uuid"],"name":d["name"],"enabled":d["enabled"]}))
                    .collect();
                (200, json!({"named_certs":devices}))
            }
            _ => (404, json!({"status":false})),
        });
    }
    if req.method != Some("POST")
        || !matches!(
            req.path,
            Some("/api/piulink/device-access" | "/api/piulink/prepared")
        )
    {
        return Ok((404, json!({"status":false})));
    }
    let obj: Value = serde_json::from_slice(&read_body(
        r,
        field("Content-Length")?,
        field("Transfer-Encoding")?,
    )?)?;
    let get = |k: &str| obj[k].as_str().context("missing device-access field");
    let gate = host.gate.as_ref().context("device access is unavailable")?;
    if req.path == Some("/api/piulink/prepared") {
        gate.prepare(&obj, || host.sessions.busy())?;
        return Ok((
            200,
            json!({"status":true,"output":obj["output"].as_str().unwrap_or("")}),
        ));
    }
    match get("action")? {
        "arm" => gate.arm(
            get("requestId")?,
            digest(get("owner")?)?,
            get("address")?.parse()?,
        )?,
        "revoke" => gate.revoke(
            obj["owner"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(digest)
                .transpose()?,
        ),
        "enroll" => {
            let name = get("name")?;
            let pem = get("certificate")?;
            ensure!(
                !name.is_empty() && name.len() <= 320 && pem.len() <= 8192,
                "invalid device"
            );
            ensure!(
                <[u8; 32]>::from(Sha256::digest(certificate(pem.as_bytes())?))
                    == digest(get("owner")?)?,
                "certificate mismatch"
            );
            host.identity.authorize_named(pem, name)?;
        }
        _ => return Ok((400, json!({"status":false}))),
    }
    Ok((200, json!({"status":true})))
}

pub fn start(host: Arc<Host>, listener: TcpListener) -> Result<()> {
    ensure!(
        listener.local_addr()?.ip().is_loopback(),
        "management requires loopback"
    );
    let tls = host.identity.admin_tls()?;
    thread::Builder::new().name("piulink-local-admin".into()).spawn(move || {
        for socket in listener.incoming().flatten() {
            let result = (|| -> Result<()> {
                socket.set_read_timeout(Some(Duration::from_secs(4)))?;
                socket.set_write_timeout(Some(Duration::from_secs(4)))?;
                let connection = ServerConnection::new(tls.clone())?;
                let mut stream = StreamOwned::new(connection, socket);
                let (code, response) = handle(&host, &mut BufReader::new(&mut stream))
                    .unwrap_or_else(|_| (400, json!({"status": false})));
                let body = response.to_string();
                let reason = match code {
                    200 => "OK",
                    401 => "Unauthorized",
                    404 => "Not Found",
                    _ => "Bad Request",
                };
                write!(stream, "HTTP/1.1 {code} {reason}\r\nContent-Length: {}\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}", body.len())?;
                stream.conn.send_close_notify();
                stream.flush()?;
                Ok(())
            })();
            if result.is_err() {eprintln!("Local management connection closed");}
        }
    })?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launch_requires_exact_certificate_address_and_single_use_id() {
        let gate = Gate::default();
        let id = uuid::Uuid::new_v4().to_string();
        let peer = "192.0.2.3".parse().unwrap();
        gate.arm(&id, Sha256::digest(b"paired").into(), peer)
            .unwrap();
        let mode = String::from("1280x720x30");
        let attempt = |cert: &[u8], source, requested: Option<&String>| {
            gate.launch(Some(&id), cert, source, requested, |_| ())
                .is_some()
        };
        assert!(!attempt(b"paired", peer, Some(&mode)));
        let mut display = json!({"requestId":id,"owner":hex::encode(Sha256::digest(b"paired")),"mode":mode,"ready":false});
        gate.prepare(&display, || false).unwrap();
        assert!(!attempt(b"paired", peer, Some(&mode)));
        display["ready"] = json!(true);
        gate.prepare(&display, || false).unwrap();
        assert!(!attempt(b"paired", peer, None));
        assert!(!attempt(b"other", peer, Some(&mode)));
        assert!(!attempt(
            b"paired",
            "192.0.2.4".parse().unwrap(),
            Some(&mode)
        ));
        assert!(attempt(b"paired", peer, Some(&mode)));
        assert!(!attempt(b"paired", peer, Some(&mode)));
    }
    #[test]
    fn accepts_chunked_dotnet_json_and_checks_body_limits() {
        assert_eq!(
            read_body(&mut &b"2\r\n{}\r\n0\r\n\r\n"[..], None, Some("chunked")).unwrap(),
            b"{}"
        );
        assert!(read_body(&mut &b""[..], Some("15000"), None).is_err());
        assert!(read_body(&mut &b""[..], Some("2"), Some("chunked")).is_err());
    }
}
