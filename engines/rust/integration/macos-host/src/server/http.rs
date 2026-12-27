use super::*;

impl Host {
    pub(super) fn accept_tunnel(self: &Arc<Self>) -> Result<()> {
        let socket = {
            let Ok(mut access) = self.access.try_lock() else {
                return Ok(());
            };
            let Some(listener) = access.tunnel_listener.as_ref() else {
                return Ok(());
            };
            if !self.authority.tunnel_active() {
                self.authority.close_invitation();
                access.invitation = None;
                access.close_tunnel();
                return Ok(());
            }
            match listener.accept() {
                Ok((socket, _)) => socket,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::InvalidInput
                    ) || matches!(
                        error.raw_os_error(),
                        Some(libc::EMFILE)
                            | Some(libc::ENFILE)
                            | Some(libc::EINVAL)
                            | Some(libc::EPROTO)
                            | Some(libc::ENOBUFS)
                            | Some(libc::ENOMEM)
                    ) =>
                {
                    return Ok(());
                }
                Err(error) => return Err(error.into()),
            }
        };
        self.accept(socket, Protocol::TunnelCompanion);
        Ok(())
    }

    pub(super) fn accept(self: &Arc<Self>, stream: TcpStream, protocol: Protocol) {
        // Relayed companion connections all arrive from the local tunnel endpoint.
        let peer_slot = if protocol == Protocol::TunnelCompanion {
            None
        } else {
            let Some(slot) = stream
                .peer_addr()
                .ok()
                .and_then(|peer| self.peers.try_acquire(peer.ip()))
            else {
                return;
            };
            Some(slot)
        };
        if self.connections.fetch_add(1, Ordering::Acquire) >= MAX_CLIENTS {
            self.connections.fetch_sub(1, Ordering::Release);
            return;
        }
        let connection = Connection(self.clone());
        let _ = thread::Builder::new()
            .name("piulink-host-http".into())
            .spawn(move || {
                let _peer_slot = peer_slot;
                if let Err(error) = connection.0.serve(stream, protocol) {
                    eprintln!("PiuLink {protocol:?} connection closed: {error}");
                }
                drop(connection);
            });
    }

    pub(super) fn serve(&self, mut socket: TcpStream, protocol: Protocol) -> Result<()> {
        socket.set_nonblocking(false)?;
        let local = HostAddress::from(socket.local_addr()?);
        let remote = HostAddress::from(socket.peer_addr()?);
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        socket.set_write_timeout(Some(Duration::from_secs(3)))?;
        if protocol == Protocol::Http {
            return self.request(&mut socket, local, remote, None, deadline);
        }
        let route = observed_channel(&[], local, remote, protocol).route;
        if protocol == Protocol::TunnelCompanion && !self.authority.tunnel_active() {
            return Ok(());
        }
        if protocol.is_companion() {
            let mut prefix = [0];
            if socket.peek(&mut prefix)? != 1 {
                return Ok(());
            }
            match prefix[0] {
                DISCOVER if self.authority.enabled() && route == ChannelRoute::Lan => {
                    socket.read_exact(&mut prefix)?;
                    socket.write_all(self.authority.host_pin().as_bytes())?;
                    return Ok(());
                }
                AUTHENTICATE if self.authority.enabled() && route != ChannelRoute::Unavailable => {
                    socket.read_exact(&mut prefix)?;
                    return self.serve_device_access(socket, local, remote, protocol, deadline);
                }
                TLS_HANDSHAKE => (),
                _ => return Ok(()),
            }
        }
        let (tls, paired) = self.identity.tls_for_mode(self.authority.enabled())?;
        let mut stream = handshake(socket, tls, deadline)?;
        let owner = peer_certificate(&stream)?;
        ensure!(
            paired.iter().any(|cert| cert.as_ref() == owner),
            "client certificate is not paired"
        );
        if protocol.is_companion() {
            let channel = observed_channel(&owner, local, remote, protocol);
            self.companion_request(&mut stream, channel, &owner, deadline)?;
        } else {
            self.request(&mut stream, local, remote, Some(&owner), deadline)?;
        }
        stream.conn.send_close_notify();
        stream.flush()?;
        Ok(())
    }

    pub(super) fn file_pair(
        &self,
        request: &CompanionRequest,
        channel: Channel,
        certificate: &[u8],
        access: &AccessState,
    ) -> (u16, Value) {
        let Some(files) = self.ready_file_transfers() else {
            return (403, json!({"error": "pairing_unavailable"}));
        };
        let (address, port) = match channel.route {
            ChannelRoute::Lan => (Some(channel.remote), files.port),
            ChannelRoute::Tunnel if access.live_file_tunnels(channel.owner).next().is_some() => {
                (None, transfer::PORT)
            }
            _ => return (403, json!({"error": "pairing_unavailable"})),
        };
        let Ok(request) = serde_json::from_slice::<PairRequest>(&request.body) else {
            return (400, json!({"error": "invalid_request"}));
        };
        if request.transport.as_deref() != Some(transfer_peers::TRANSPORT) {
            return (409, json!({"error": "transfer_update_required"}));
        }
        let receiver_port = address.and(request.receiver_port);
        let tunnel_directory = (channel.route == ChannelRoute::Tunnel)
            .then_some(request.receiver_port)
            .flatten()
            .map(|_| request.directory_v1);
        match files.peers.bind(certificate, request, address) {
            Ok(Some(token)) => {
                if let Some(enabled) = tunnel_directory {
                    let mut routes = access.live_file_tunnels(channel.owner);
                    if let Some(route) = routes.next().filter(|_| routes.next().is_none()) {
                        route.directory_v1.store(enabled, Ordering::Release);
                    }
                }
                let mut reply = json!({"status": "ready", "token": token.as_str(), "port": port, "transport": transfer_peers::TRANSPORT, "directoryV1": true});
                if let Some(receiver_port) = receiver_port {
                    reply["receiverPort"] = json!(receiver_port);
                }
                (200, reply)
            }
            Ok(None) => (400, json!({"error": "invalid_request"})),
            Err(error) => {
                eprintln!("File transfer pairing failed: {error:#}");
                (503, json!({"error": "pairing_failed"}))
            }
        }
    }

    pub(super) fn request(
        &self,
        stream: &mut (impl Read + Write),
        local: HostAddress,
        remote: HostAddress,
        owner: Option<&[u8]>,
        deadline: Instant,
    ) -> Result<()> {
        let mut header = Zeroizing::new(Vec::with_capacity(1024));
        let mut buffer = Zeroizing::new([0u8; 2048]);
        while !header.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            ensure!(
                Instant::now() < deadline && header.len() < REQUEST_LIMIT,
                "HTTP request limit"
            );
            let size = stream.read(&mut *buffer)?;
            ensure!(size != 0, "HTTP peer closed");
            header.extend_from_slice(&buffer[..size]);
        }
        let body_offset = header
            .windows(4)
            .position(|bytes| bytes == b"\r\n\r\n")
            .map(|pos| pos + 4)
            .context("missing HTTP header terminator")?;
        let (method_is_post, path_owned, content_length) = {
            let mut fields = [httparse::EMPTY_HEADER; 48];
            let mut request = httparse::Request::new(&mut fields);
            let parsed = match request.parse(&header)? {
                httparse::Status::Complete(n) => n,
                httparse::Status::Partial => bail!("expected complete HTTP request"),
            };
            ensure!(parsed == body_offset, "malformed HTTP header terminator");
            let target = request.path.context("missing path")?;
            let (p, _) = target.split_once('?').unwrap_or((target, ""));
            ensure!(
                request.method == Some("GET")
                    || (request.method == Some("POST") && p == "/piulink/auto-unlock"),
                "expected GET request"
            );
            let mut content_length = None;
            for h in request.headers.iter() {
                ensure!(
                    !h.name.eq_ignore_ascii_case("transfer-encoding"),
                    "Transfer-Encoding not supported"
                );
                if h.name.eq_ignore_ascii_case("content-length") {
                    ensure!(content_length.is_none(), "duplicate Content-Length header");
                    let value = std::str::from_utf8(h.value)
                        .context("invalid Content-Length header")?
                        .trim();
                    ensure!(
                        !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()),
                        "invalid Content-Length header"
                    );
                    content_length = Some(
                        value
                            .parse::<usize>()
                            .context("invalid Content-Length header")?,
                    );
                }
            }
            (
                request.method == Some("POST"),
                target.to_owned(),
                content_length,
            )
        };
        let (path, query) = path_owned.split_once('?').unwrap_or((&path_owned, ""));
        let mut args = Query::new();
        for (key, value) in form_urlencoded::parse(query.as_bytes()) {
            ensure!(
                args.insert(key.to_ascii_lowercase(), value.into_owned())
                    .is_none(),
                "duplicate query field"
            );
        }
        let paired = owner.filter(|cert| self.admitted(cert).unwrap_or(false));
        let mut status_message: Option<String> = None;
        let (code, body) = match (path, paired) {
            ("/piulink/auto-unlock", Some(cert)) if method_is_post => {
                let authorized = {
                    let _access = self.access.lock().unwrap_or_else(|e| e.into_inner());
                    let route_ok = enrollment_transport::local_route(local, remote)
                        || (local.ip().is_loopback()
                            && remote.ip().is_loopback()
                            && self.authority.tunnel_active());
                    route_ok
                        && self.admitted(cert)?
                        && (self
                            .authority
                            .has_active_grant(certificate_owner(cert), local, remote)
                            || self.sessions.resume_application(cert).is_some())
                };
                if !authorized {
                    (403, String::new())
                } else {
                    const MAX_UNLOCK_BODY: usize = 1024;
                    let total_len = content_length.unwrap_or(0);
                    if total_len == 0 || total_len > MAX_UNLOCK_BODY {
                        (400, "<auto_unlock>invalid</auto_unlock>".into())
                    } else {
                        let mut raw_body = Zeroizing::new(Vec::with_capacity(total_len));
                        let already = &header[body_offset..];
                        let take_now = already.len().min(total_len);
                        raw_body.extend_from_slice(&already[..take_now]);
                        while raw_body.len() < total_len {
                            ensure!(Instant::now() < deadline, "HTTP auto-unlock body timeout");
                            let remaining = total_len - raw_body.len();
                            let chunk = remaining.min(buffer.len());
                            let n = stream.read(&mut buffer[..chunk])?;
                            ensure!(n != 0, "HTTP peer closed");
                            raw_body.extend_from_slice(&buffer[..n]);
                        }
                        #[derive(Deserialize)]
                        struct AutoUnlockBody {
                            credential: String,
                        }
                        impl Drop for AutoUnlockBody {
                            fn drop(&mut self) {
                                use zeroize::Zeroize;
                                self.credential.zeroize();
                            }
                        }
                        match serde_json::from_slice::<AutoUnlockBody>(&raw_body) {
                            Ok(mut payload)
                                if crate::auto_unlock::valid_credential(&payload.credential) =>
                            {
                                let cred = Zeroizing::new(std::mem::take(&mut payload.credential));
                                let outcome = crate::auto_unlock::trigger(cred);
                                (200, format!("<auto_unlock>{}</auto_unlock>", outcome.as_str()))
                            }
                            _ => (400, "<auto_unlock>invalid</auto_unlock>".into()),
                        }
                    }
                }
            }
            ("/piulink/auto-unlock", None) if method_is_post => (403, String::new()),
            ("/serverinfo", paired) => {
                let _access = self.access.lock().unwrap_or_else(|e| e.into_inner());
                let paired = args.contains_key("uniqueid")
                    && paired.is_some_and(|cert| self.admitted(cert).unwrap_or(false));
                (200, self.server_info(local, remote, paired))
            }
            ("/pair", None) => (403, "<paired>0</paired>".into()),
            ("/pair", Some(_)) if args.get("phrase").is_some_and(|v| v == "pairchallenge") => {
                (200, "<paired>1</paired>".into())
            }
            ("/applist", Some(cert)) => {
                let _access = self.access.lock().unwrap_or_else(|e| e.into_inner());
                if self.admitted(cert)? {
                    (200, self.application_list())
                } else {
                    (403, String::new())
                }
            }
            ("/appasset", Some(cert)) => {
                let admitted = {
                    let _access = self.access.lock().unwrap_or_else(|e| e.into_inner());
                    self.admitted(cert)?
                };
                if admitted {
                    let id = args.get("appid").and_then(|id| id.parse::<i32>().ok());
                    let cover = id
                        .filter(|id| *id != crate::applications::DESKTOP)
                        .and_then(|id| {
                            self.catalog
                                .cover(id, self.sessions.capture_path())
                                .ok()
                                .flatten()
                        });
                    let still_admitted = {
                        let _access = self.access.lock().unwrap_or_else(|e| e.into_inner());
                        self.admitted(cert)?
                    };
                    if !still_admitted {
                        (403, String::new())
                    } else if id == Some(crate::applications::DESKTOP) {
                        return reply(stream, "image/png", DESKTOP_ART);
                    } else if let Some(cover) = cover {
                        return reply(stream, "image/png", &cover);
                    } else {
                        (404, String::new())
                    }
                } else {
                    (403, String::new())
                }
            }
            ("/launch" | "/resume", Some(cert)) => {
                let (launch_code, launch_body, launch_message) =
                    self.launch(cert, local, remote, args, path == "/resume")?;
                if launch_code == 200 {
                    if path == "/launch" {
                        self.remote_scale_percent.store(0, Ordering::Release);
                    }
                    if let Ok(state) = self.identity.state() {
                        if let Ok(Some(name)) = paired_clients::name_for_cert(&state, cert) {
                            println!("Client session active: {name}");
                        }
                    }
                }
                status_message = launch_message;
                (launch_code, launch_body)
            }
            ("/cancel", Some(cert)) => {
                let (cancelled, stopping) = {
                    let _access = self.access.lock().unwrap_or_else(|e| e.into_inner());
                    if self.admitted(cert)? {
                        match self.sessions.detach_cancel_any() {
                            Some(stopping) => (true, stopping),
                            None => (false, None),
                        }
                    } else {
                        (false, None)
                    }
                };
                if let Some(stopping) = stopping {
                    stopping.join();
                }
                if cancelled {
                    self.remote_scale_percent.store(0, Ordering::Release);
                    println!("Client session ended");
                }
                (
                    if cancelled { 200 } else { 403 },
                    format!("<cancel>{}</cancel>", u8::from(cancelled)),
                )
            }
            ("/applist" | "/appasset" | "/launch" | "/resume" | "/cancel", None) => {
                if matches!(path, "/launch" | "/resume") {
                    eprintln!("Launch rejected (403): client certificate missing or unpaired ({path})");
                    status_message = Some("client not paired".into());
                }
                (403, String::new())
            }
            _ => (404, String::new()),
        };
        let status_attr = status_message.as_deref().map_or_else(String::new, |msg| {
            format!(" status_message=\"{}\"", escape(msg).replace('"', "&quot;"))
        });
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><root status_code=\"{code}\"{status_attr}>{body}</root>"
        );
        reply(stream, "text/xml; charset=utf-8", xml.as_bytes())?;
        if code == 200 && path == "/pair" && paired.is_some() {
            println!("Client pairing verified: {}", network::address_text(remote));
        }
        Ok(())
    }

    pub(super) fn application_list(&self) -> String {
        let hdr = u8::from(self.sessions.codecs().hevc >= 3);
        let applications = self.catalog.list().unwrap_or_else(|error| {
            eprintln!("Published applications unavailable: {error}");
            vec![Application::desktop()]
        });
        applications
            .iter()
            .map(|app| {
                format!(
            "<App><IsHdrSupported>{hdr}</IsHdrSupported><AppTitle>{}</AppTitle><ID>{}</ID></App>",
            escape(&app.name), app.id,
        )
            })
            .collect()
    }

    pub(super) fn launch(
        &self,
        cert: &[u8],
        local: HostAddress,
        remote: HostAddress,
        args: Query,
        resume: bool,
    ) -> Result<(u16, String, Option<String>)> {
        let tag = if resume { "resume" } else { "gamesession" };
        let rejection = |status, message: String| {
            (status, format!("<{tag}>0</{tag}>"), Some(message))
        };
        let mut access = self.access.lock().unwrap_or_else(|e| e.into_inner());
        if !self.admitted(cert)? {
            eprintln!("Launch rejected (403): client certificate is not admitted");
            return Ok(rejection(403, "client not authorized".into()));
        }
        let protected = self.authority.enabled();
        let prepared_request = args.get("piulinkprepared").map(String::as_str);
        let mut channel = observed_channel(cert, local, remote, Protocol::GameStreamTls);
        // The dedicated companion relay proves authorization. GameStream still
        // arrives on its standard port and must present that exact bound lease.
        if access.is_tunnel_launch(prepared_request, channel) {
            channel.route = ChannelRoute::Tunnel;
        }
        if protected
            && (!self.authority.route_enabled(channel)
                || prepared_request.is_none_or(str::is_empty))
        {
            eprintln!(
                "Launch rejected (403): protected route not enabled or missing piulinkprepared lease"
            );
            return Ok(rejection(403, "display lease required".into()));
        }
        let id = if resume {
            self.sessions.resume_application(cert)
        } else {
            args.get("appid").and_then(|id| id.parse::<i32>().ok())
        };
        let Some(id) = id else {
            eprintln!("Launch rejected (404): application not found (resume={resume})");
            return Ok(rejection(404, "application not found".into()));
        };
        let application = match self.catalog.application(id) {
            Ok(Some(application)) => application,
            Ok(None) => {
                eprintln!("Launch rejected (404): application id {id} not found in catalog");
                return Ok(rejection(404, "application not found".into()));
            }
            Err(error) => {
                eprintln!("Published applications unavailable: {error:#}");
                return Ok(rejection(
                    503,
                    format!("published applications unavailable: {error}"),
                ));
            }
        };
        let Some(preparation) = access.launch_display(prepared_request, channel, protected) else {
            eprintln!("Launch rejected (403): prepared display lease is invalid or expired");
            return Ok(rejection(403, "prepared display lease invalid".into()));
        };
        let application = if resume {
            LaunchApplication::Resume(id)
        } else {
            LaunchApplication::Open(application)
        };
        match self
            .sessions
            .launch(cert, local, remote, args, application, preparation)
        {
            Ok(port) => Ok((
                200,
                format!(
                    "<sessionUrl0>rtspenc://{}</sessionUrl0><{tag}>1</{tag}>",
                    network::rtsp_authority(local, port),
                ),
                None,
            )),
            Err(error) => {
                eprintln!("Start stream failed: {error:#}");
                Ok(rejection(503, format!("{error:#}")))
            }
        }
    }

    pub(super) fn server_info(&self, local: HostAddress, remote: HostAddress, paired: bool) -> String {
        let app = self.sessions.current_application().unwrap_or(0);
        let codecs = self.sessions.codecs();
        let mac = if paired {
            enrollment_transport::wake_mac(local, remote)
                .or_else(enrollment_transport::primary_wake_mac)
        } else {
            None
        };
        let state = if app == 0 {
            "SUNSHINE_SERVER_FREE"
        } else {
            "SUNSHINE_SERVER_BUSY"
        };
        let paired_tags = if paired {
            format!(
                "<PiuLinkLocked>{}</PiuLinkLocked><PiuLinkGamepadModes>{}</PiuLinkGamepadModes>",
                u8::from(crate::auto_unlock::can_auto_unlock()),
                if crate::gamepad_native::authorized() { "auto" } else { "none" }
            )
        } else {
            String::new()
        };
        format!(
            concat!(
                "<hostname>{}</hostname><uniqueid>{}</uniqueid>",
                "<appversion>7.1.431.-1</appversion><GfeVersion>3.23.0.74</GfeVersion>",
                "<HttpsPort>{}</HttpsPort><ExternalPort>{}</ExternalPort><PiuLinkCompanionPort>{}</PiuLinkCompanionPort>",
                "<LocalIP>{}</LocalIP><PiuLinkDeviceAccess>{}</PiuLinkDeviceAccess><mac>{}</mac>",
                "<PiuLinkSessionClipboard>{}</PiuLinkSessionClipboard>",
                "<PairStatus>{}</PairStatus><currentgame>{}</currentgame>",
                "<state>{}</state><ServerCodecModeSupport>{}</ServerCodecModeSupport><MaxLumaPixelsHEVC>{}</MaxLumaPixelsHEVC><piulink_control>1</piulink_control>{}"
            ),
            escape(&self.name),
            escape(&self.identity.id),
            self.port - 5,
            self.port,
            self.companion_port,
            local.advertised_ipv4(),
            u8::from(self.authority.enabled()),
            mac.as_deref().unwrap_or("00:00:00:00:00:00"),
            u8::from(self.clipboard.is_some()),
            u8::from(paired),
            app,
            state,
            codecs.flags(),
            codecs.max_hevc_luma(),
            paired_tags
        )
    }
}

pub(super) fn handshake(
    mut socket: TcpStream,
    settings: Arc<ServerConfig>,
    deadline: Instant,
) -> Result<StreamOwned<ServerConnection, TcpStream>> {
    let mut connection = ServerConnection::new(settings)?;
    while connection.is_handshaking() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "TLS handshake timed out");
        socket.set_read_timeout(Some(remaining.min(Duration::from_secs(2))))?;
        connection.complete_io(&mut socket)?;
    }
    Ok(StreamOwned::new(connection, socket))
}

pub(super) fn peer_certificate(stream: &StreamOwned<ServerConnection, TcpStream>) -> Result<Vec<u8>> {
    let certificate = stream
        .conn
        .peer_certificates()
        .and_then(|certs| certs.first())
        .context("client certificate required")?;
    Ok(certificate.as_ref().to_vec())
}

pub(super) fn certificate_pem(certificate: &[u8]) -> String {
    let encoded = BASE64.encode(certificate);
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in encoded.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(line).expect("base64 is ASCII"));
        pem.push('\n');
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    pem
}

pub(super) fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub(super) fn reply(out: &mut impl Write, content: &str, body: &[u8]) -> Result<()> {
    write!(out, "HTTP/1.1 200 OK\r\nContent-Type: {content}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
    out.write_all(body)?;
    out.flush()?;
    Ok(())
}
