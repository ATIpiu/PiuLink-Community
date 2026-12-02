use rand::RngCore;
use roxmltree::{Document, Node};
use serde::Deserialize;
use std::{
    collections::HashSet,
    io,
    net::{SocketAddr, TcpStream},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

#[path = "native_session/identity.rs"]
mod identity;
#[cfg(windows)]
#[path = "native_session/pairing.rs"]
mod pairing;
#[path = "native_session/wire.rs"]
mod wire;

use identity::Identity;
use wire::{DeadlineSocket, Endpoint};

#[cfg(windows)]
pub(crate) use pairing::{pair, NativePair};
pub(crate) use wire::HttpResponse;

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const TLS_TIMEOUT: Duration = Duration::from_secs(10);
const HTTP_TIMEOUT: Duration = Duration::from_secs(25);
const QUIT_TIMEOUT: Duration = Duration::from_secs(10);
const XML_LIMIT: usize = 32 * 1024;
const COMPANION_PORT: u16 = 48011;

struct HostStatus {
    id: String,
    https_port: Option<u16>,
}

pub(crate) struct NativeDisplay {
    pub id: String,
    pub name: String,
}

pub(crate) struct PairedHost {
    endpoint: Endpoint,
    peer: SocketAddr,
    status: HostStatus,
    identity: Identity,
    config: Arc<rustls::ClientConfig>,
}

impl PairedHost {
    pub(crate) fn discover(address: &str) -> Result<Self, String> {
        let (endpoint, peer, status) = discover_endpoint(address)?;
        let identity = Identity::read(&status.id)?;
        let config = identity.client_config();
        Ok(Self {
            endpoint,
            peer,
            status,
            identity,
            config,
        })
    }

    pub(crate) fn host(&self) -> &str {
        &self.endpoint.host
    }

    pub(crate) fn host_id(&self) -> &str {
        &self.status.id
    }

    pub(crate) fn endpoint_port(&self) -> u16 {
        self.endpoint.port
    }

    pub(crate) fn client_cert(&self) -> &[u8] {
        self.identity.client_cert()
    }

    pub(crate) fn server_config(&self) -> Result<Arc<rustls::ServerConfig>, String> {
        Ok(self.identity.server_config())
    }

    fn connect_tls(
        &self,
        port: u16,
        deadline: Instant,
    ) -> Result<rustls::StreamOwned<rustls::ClientConnection, DeadlineSocket>, String> {
        let mut addr = self.peer;
        addr.set_port(port);
        let mut socket = DeadlineSocket::connect(addr, deadline)?;
        let hostname = self.endpoint.server_name()?;
        let mut connection = rustls::ClientConnection::new(self.config.clone(), hostname)
            .map_err(|_| "无法初始化安全连接。".to_owned())?;
        while connection.is_handshaking() {
            connection.complete_io(&mut socket).map_err(tls_error)?;
        }
        Ok(rustls::StreamOwned::new(connection, socket))
    }

    pub(crate) fn open_tls(
        &self,
        port: u16,
    ) -> Result<rustls::StreamOwned<rustls::ClientConnection, TcpStream>, String> {
        let stream = self.connect_tls(port, Instant::now() + TLS_TIMEOUT)?;
        let socket = stream.sock.into_inner();
        socket
            .set_read_timeout(Some(HTTP_TIMEOUT))
            .map_err(wire::io_error)?;
        socket
            .set_write_timeout(Some(HTTP_TIMEOUT))
            .map_err(wire::io_error)?;
        Ok(rustls::StreamOwned::new(stream.conn, socket))
    }

    pub(crate) fn request(
        &self,
        port: u16,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        max_body: usize,
    ) -> Result<HttpResponse, String> {
        self.request_until(
            port,
            method,
            path,
            headers,
            body,
            max_body,
            Instant::now() + HTTP_TIMEOUT,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn request_until(
        &self,
        port: u16,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        max_body: usize,
        deadline: Instant,
    ) -> Result<HttpResponse, String> {
        let mut stream = self.connect_tls(port, deadline.min(Instant::now() + TLS_TIMEOUT))?;
        stream.sock.set_deadline(deadline);
        wire::request(
            &mut stream,
            &self.endpoint.authority(port),
            method,
            path,
            headers,
            body,
            max_body,
        )
    }

    fn game_request(&self, action: &str, deadline: Instant) -> Result<HttpResponse, String> {
        let port = self
            .status
            .https_port
            .ok_or("Host 未公布有效的 HTTPS 控制端口。")?;
        self.request_until(
            port,
            "GET",
            &game_path(action),
            &[],
            &[],
            XML_LIMIT,
            deadline,
        )
    }
}

pub(crate) fn apps(address: &str) -> Result<Vec<String>, String> {
    let host = PairedHost::discover(address)?;
    let response = host.game_request("applist", Instant::now() + HTTP_TIMEOUT)?;
    require_success(&response)?;
    let xml = parse_xml(&response.body)?;
    let root = success_root(&xml)?;
    let mut names = Vec::new();
    for app in root.children().filter(|node| node.has_tag_name("App")) {
        let name = child_text(app, "AppTitle")
            .filter(|name| !name.trim().is_empty())
            .ok_or("Host 返回了无效的应用列表。")?;
        names.push(name.to_owned());
    }
    Ok(names)
}

pub(crate) fn displays(address: &str) -> Result<Vec<NativeDisplay>, String> {
    let host = PairedHost::discover(address)?;
    let response = host.request(COMPANION_PORT, "GET", "/v1/displays", &[], &[], 128 * 1024)?;
    require_success(&response)?;
    parse_displays(&response.body)
}

pub(crate) fn quit(address: &str) -> Result<(), String> {
    let host = PairedHost::discover(address)?;
    let deadline = Instant::now() + QUIT_TIMEOUT;
    // A lost response still allows the Host to have received the request.
    let response = host.game_request("cancel", deadline)?;
    let xml = parse_xml(&response.body)?;
    let root = xml.root_element();
    let pending = matches!(response.status, 200 | 503)
        && root.has_tag_name("root")
        && root.attribute("status_code") == Some("503")
        && child_text(root, "cancel") == Some("0")
        && child_text(root, "cancelpending") == Some("1");
    if !pending {
        require_success(&response)?;
        let root = success_root(&xml)?;
        if child_text(root, "cancel") != Some("1") {
            return Err("Host 未接受结束串流的请求。".into());
        }
    }
    loop {
        let response = host.game_request("serverinfo", deadline)?;
        require_success(&response)?;
        let xml = parse_xml(&response.body)?;
        let root = success_root(&xml)?;
        if idle(root, host.host_id())? {
            return Ok(());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("等待 Host 结束串流超时。".into());
        }
        thread::sleep(remaining.min(Duration::from_millis(150)));
    }
}

fn discover_endpoint(address: &str) -> Result<(Endpoint, SocketAddr, HostStatus), String> {
    let endpoint = Endpoint::parse(address)?;
    let mut stream = endpoint.connect(Instant::now() + PROBE_TIMEOUT)?;
    let peer = stream.peer_addr()?;
    let response = wire::request(
        &mut stream,
        &endpoint.authority(endpoint.port),
        "GET",
        "/serverinfo",
        &[],
        &[],
        XML_LIMIT,
    )?;
    require_success(&response)?;
    let xml = parse_xml(&response.body)?;
    let root = success_root(&xml)?;
    let status = HostStatus {
        id: child_text(root, "uniqueid")
            .filter(|id| !id.trim().is_empty() && id.len() <= 128)
            .ok_or("Host 未公布有效的设备标识。")?
            .to_owned(),
        https_port: child_text(root, "HttpsPort")
            .and_then(|port| port.parse().ok())
            .filter(|port| *port != 0),
    };
    Ok((endpoint, peer, status))
}

fn tls_error(error: io::Error) -> String {
    if let Some(rustls::Error::InvalidCertificate(_)) =
        error.get_ref().and_then(|err| err.downcast_ref())
    {
        return "Host 的证书与已配对记录不符，请检查地址并重新配对。".into();
    }
    wire::io_error(error)
}

fn game_path(action: &str) -> String {
    let mut request_id = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut request_id);
    request_id[6] = (request_id[6] & 0x0f) | 0x40;
    request_id[8] = (request_id[8] & 0x3f) | 0x80;
    let suffix: String = request_id
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("/{action}?uniqueid=0123456789ABCDEF&uuid={suffix}")
}

fn require_success(response: &HttpResponse) -> Result<(), String> {
    if (200..300).contains(&response.status) {
        Ok(())
    } else {
        Err(format!("Host 请求失败（HTTP {}）。", response.status))
    }
}

fn parse_xml(bytes: &[u8]) -> Result<Document<'_>, String> {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|xml| Document::parse(xml).ok())
        .ok_or_else(|| "Host 返回的数据格式无效。".into())
}

fn success_root<'a, 'input>(xml: &'a Document<'input>) -> Result<Node<'a, 'input>, String> {
    let root = xml.root_element();
    match (root.has_tag_name("root"), root.attribute("status_code")) {
        (true, None | Some("200")) => Ok(root),
        (true, Some(code)) => match code.parse::<u16>() {
            Ok(code) => Err(format!("Host 拒绝了请求（{code}）。")),
            Err(_) => Err("Host 返回的状态无效。".into()),
        },
        _ => Err("Host 返回的数据格式无效。".into()),
    }
}

fn child_text<'a, 'input>(root: Node<'a, 'input>, tag: &str) -> Option<&'a str> {
    root.children()
        .find(|node| node.has_tag_name(tag))
        .and_then(|node| node.text())
}

fn idle(root: Node<'_, '_>, host_id: &str) -> Result<bool, String> {
    let paired = child_text(root, "PairStatus") == Some("1");
    let known = child_text(root, "uniqueid").is_some_and(|id| id.eq_ignore_ascii_case(host_id));
    if !paired || !known {
        return Err("Host 没有确认当前配对身份。".into());
    }
    let game = child_text(root, "currentgame").and_then(|game| game.parse::<u32>().ok());
    let state = child_text(root, "state");
    match (game, state) {
        (Some(game), Some(state)) if state.ends_with("_SERVER_FREE") => Ok(game == 0),
        (Some(_), Some(state)) if state.ends_with("_SERVER_BUSY") => Ok(false),
        _ => Err("Host 未返回有效的串流状态。".into()),
    }
}

fn parse_displays(bytes: &[u8]) -> Result<Vec<NativeDisplay>, String> {
    #[derive(Deserialize)]
    struct Inventory {
        displays: Vec<Display>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Display {
        capture_index: u32,
        device_id: String,
        #[serde(default)]
        name: Option<String>,
    }
    let inventory: Inventory =
        serde_json::from_slice(bytes).map_err(|_| "Host 返回的屏幕数据无效。")?;
    if inventory.displays.is_empty() {
        return Err("Host 没有返回可用的屏幕。".into());
    }
    let mut ids = HashSet::new();
    inventory
        .displays
        .into_iter()
        .map(|display| {
            if display.device_id.trim().is_empty() || !ids.insert(display.device_id.to_lowercase())
            {
                return Err("Host 返回的屏幕标识无效。".into());
            }
            let name = display
                .name
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| format!("Display {}", u64::from(display.capture_index) + 1));
            Ok(NativeDisplay {
                id: display.device_id,
                name,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_only_for_confirmed_free_status() {
        let body = |state: &str, game| {
            format!(
            "<root><PairStatus>1</PairStatus><uniqueid>abc</uniqueid><currentgame>{game}</currentgame><state>{state}</state></root>"
        )
        };
        let free = body("SUNSHINE_SERVER_FREE", 0);
        let xml = parse_xml(free.as_bytes()).unwrap();
        assert!(idle(xml.root_element(), "ABC").unwrap());
        assert!(idle(xml.root_element(), "unrelated").is_err());
        let busy = body("SUNSHINE_SERVER_BUSY", 4);
        let xml = parse_xml(busy.as_bytes()).unwrap();
        assert!(!idle(xml.root_element(), "abc").unwrap());
    }

    #[test]
    fn rejects_duplicate_display_ids_and_names_unnamed_displays() {
        let displays =
            parse_displays(br#"{"displays":[{"captureIndex":2,"deviceId":"screenA"}]}"#).unwrap();
        assert_eq!(displays[0].name, "Display 3");
        let duplicate = br#"{"displays":[{"captureIndex":0,"deviceId":"A"},{"captureIndex":1,"deviceId":"a","name":"Screen"}]}"#;
        assert!(parse_displays(duplicate).is_err());
    }
}
