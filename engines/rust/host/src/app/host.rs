use crate::{
    adapter_mac, admin, app_catalog, app_id, audio_route, auto_unlock, codec, codec_support,
    display, display_modes, encoder_policy, engine_config, identity::Identity,
    listener::HostAddress, mdns, owned_vdd_client, peer_limit, session, stream_mouse_keys,
    upnp_worker, DeadlineStream, Query, parse_http_content_length,
};
use super::runtime::{release_leased_owned_vdd, PRE_HEADER_IDLE_SECS};
use anyhow::{ensure, Context, Result};
use rustls::{ServerConnection, StreamOwned};
use std::{
    env,
    io::{Read, Write},
    net::TcpStream,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) struct Host {
    pub(crate) catalog: app_catalog::Catalog,
    pub(crate) advertised_encoder: Mutex<Option<encoder_policy::Selection>>,
    pub(crate) identity: Identity,
    pub(crate) sessions: session::Sessions,
    pub(crate) name: String,
    pub(crate) port: u16,
    pub(crate) connections: AtomicUsize,
    pub(crate) peers: peer_limit::PeerLimiter,
    pub(crate) gate: Option<admin::Gate>,
    pub(crate) owned_vdd: Option<owned_vdd_client::Client>,
    pub(crate) upnp: Vec<upnp_worker::Worker>,
    pub(crate) discovery: Mutex<Option<mdns::Publisher>>,
}

pub(crate) struct HostConnectionGuard(pub(crate) Arc<Host>);

impl HostConnectionGuard {
    pub(crate) fn try_acquire(host: &Arc<Host>, max: usize) -> Option<Self> {
        let mut curr = host.connections.load(Ordering::Acquire);
        loop {
            if curr >= max {
                return None;
            }
            match host.connections.compare_exchange_weak(
                curr,
                curr + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self(Arc::clone(host))),
                Err(next) => curr = next,
            }
        }
    }
}

impl Drop for HostConnectionGuard {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Host {
    pub(crate) fn video_selection(&self) -> Result<Option<encoder_policy::Selection>> {
        let current = self.sessions.active_encoder();
        let mut advertised = self
            .advertised_encoder
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(encoder) = current {
            *advertised = Some(encoder);
        } else {
            let video = self.catalog.current_video();
            if let Ok(selection) = codec::select(&video) {
                *advertised = selection;
            }
        }
        Ok(*advertised)
    }

    fn video_support(&self) -> Result<codec_support::CodecSupport> {
        Ok(self.video_support_and_availability()?.0)
    }

    fn video_support_and_availability(
        &self,
    ) -> Result<(codec_support::CodecSupport, codec_support::EncoderAvailability)> {
        let selection = self.video_selection()?;
        let support = selection.map_or(codec_support::CodecSupport::AVC_ONLY, |sel| sel.support);
        let availability = codec_support::CodecSupport::availability(selection.is_some(), support);
        if availability == codec_support::EncoderAvailability::Unavailable {
            eprintln!(
                "Host discovery: no usable video encoder available (advertising AVC_ONLY flags for GameStream compatibility; stream launch will reject until an encoder is ready)"
            );
        }
        Ok((support, availability))
    }

    fn server_info(
        &self,
        authenticated: bool,
        has_unique_id: bool,
        local: HostAddress,
    ) -> Result<String> {
        let (current_app, _) = self.sessions.status();
        let (codecs, encoder_availability) = self.video_support_and_availability()?;
        let mac = adapter_mac::server_info_mac(authenticated, local);
        let paired_tags = if authenticated {
            format!(
                "<PiuLinkLocked>{}</PiuLinkLocked><PiuLinkGamepadModes>{}</PiuLinkGamepadModes><PiuLinkEncoderState>{}</PiuLinkEncoderState>",
                u8::from(auto_unlock::can_auto_unlock()),
                self.catalog.input.client_gamepad_modes(),
                encoder_availability.as_str()
            )
        } else {
            String::new()
        };
        Ok(format!(
            concat!(
                "<hostname>{}</hostname><uniqueid>{}</uniqueid>",
                "<appversion>7.1.431.-1</appversion><GfeVersion>3.23.0.74</GfeVersion>",
                "<HttpsPort>{}</HttpsPort><ExternalPort>{}</ExternalPort>",
                "<LocalIP>{}</LocalIP><PiuLinkDeviceAccess>{}</PiuLinkDeviceAccess><mac>{}</mac>",
                "<PairStatus>{}</PairStatus><currentgame>{}</currentgame>",
                "<state>{}</state><ServerCodecModeSupport>{}</ServerCodecModeSupport>",
                "<MaxLumaPixelsHEVC>{}</MaxLumaPixelsHEVC><piulink_control>1</piulink_control>{}"
            ),
            escape(&self.name),
            escape(&self.identity.id),
            self.port - 5,
            self.port,
            local.advertised_ipv4(),
            u8::from(self.gate.is_some()),
            mac,
            u8::from(authenticated && has_unique_id),
            current_app.unwrap_or(0),
            if current_app.is_some() {
                "SUNSHINE_SERVER_BUSY"
            } else {
                "SUNSHINE_SERVER_FREE"
            },
            codecs.flags(), codecs.max_hevc_luma(), paired_tags
        ))
    }

    fn request(
        &self,
        stream: &mut (impl Read + Write),
        peer: HostAddress,
        local: HostAddress,
        owner: Option<&[u8]>,
    ) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(10);
        // A read may already contain part of the POST body, even for rejected requests.
        let mut header = zeroize::Zeroizing::new(Vec::with_capacity(16384 + 2048));
        let mut chunk = zeroize::Zeroizing::new([0u8; 2048]);
        while !header.windows(4).any(|s| s == b"\r\n\r\n") {
            ensure!(
                Instant::now() < deadline && header.len() < 16384,
                "request header exceeded limit"
            );
            let n = stream.read(&mut chunk[..])?;
            ensure!(n > 0, "connection closed");
            header.extend_from_slice(&chunk[..n]);
        }
        let method_is_post;
        let path_owned: String;
        let mut q = Query::new();
        let content_length;
        let body_offset;
        {
            let mut fields = [httparse::EMPTY_HEADER; 48];
            let mut req = httparse::Request::new(&mut fields);
            let httparse::Status::Complete(offset) = req.parse(&header)? else {
                anyhow::bail!("incomplete HTTP request");
            };
            body_offset = offset;
            let method = req.method.context("missing HTTP method")?;
            let target = req.path.context("missing request target")?;
            let (p, query) = target.split_once('?').unwrap_or((target, ""));
            ensure!(
                method == "GET" || (method == "POST" && p == "/piulink/auto-unlock"),
                "unexpected HTTP method"
            );
            method_is_post = method == "POST";
            path_owned = p.to_owned();
            content_length = match parse_http_content_length(req.headers) {
                Ok(len) => len,
                Err(_) => {
                    let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"400\"/>";
                    let response = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/xml; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        xml.len(),
                        xml
                    );
                    stream.write_all(response.as_bytes())?;
                    stream.flush()?;
                    return Ok(());
                }
            };
            for (key, value) in form_urlencoded::parse(query.as_bytes()) {
                ensure!(
                    q.insert(key.to_ascii_lowercase(), value.into_owned())
                        .is_none(),
                    "duplicate parameter"
                );
            }
        }
        let path = path_owned.as_str();
        let authenticated = match owner {
            Some(owner) => self.identity.authorized(owner)?,
            None => false,
        };
        let mut status_message: Option<String> = None;
        let (code, body) = match path {
            "/piulink/auto-unlock" if method_is_post => {
                if !authenticated {
                    eprintln!("Host /piulink/auto-unlock rejected with 403: unauthenticated client ({peer:?})");
                    (403, String::new())
                } else if !self.catalog.auto_unlock_enabled() {
                    eprintln!("Host /piulink/auto-unlock rejected with 403: disabled by host preference ({peer:?})");
                    (403, "<auto_unlock>disabled</auto_unlock>".into())
                } else {
                    const MAX_UNLOCK_BODY: usize = 1024;
                    let total_len = content_length.unwrap_or(0);
                    if total_len == 0 || total_len > MAX_UNLOCK_BODY {
                        (400, "<auto_unlock>invalid</auto_unlock>".into())
                    } else {
                        let mut raw_body = zeroize::Zeroizing::new(Vec::with_capacity(total_len));
                        let already = &header[body_offset..];
                        let take_now = already.len().min(total_len);
                        raw_body.extend_from_slice(&already[..take_now]);
                        if raw_body.len() < total_len {
                            let start = raw_body.len();
                            raw_body.resize(total_len, 0);
                            stream.read_exact(&mut raw_body[start..])?;
                        }
                        header.fill(0);
                        chunk.fill(0);
                        #[derive(serde::Deserialize)]
                        struct AutoUnlockBody {
                            credential: String,
                        }
                        match serde_json::from_slice::<AutoUnlockBody>(&raw_body) {
                            Ok(payload) => {
                                let credential = zeroize::Zeroizing::new(payload.credential);
                                if auto_unlock::valid_credential(&credential) {
                                    let outcome = auto_unlock::trigger(credential);
                                    (200, format!("<auto_unlock>{}</auto_unlock>", outcome.as_str()))
                                } else {
                                    (400, "<auto_unlock>invalid</auto_unlock>".into())
                                }
                            }
                            _ => (400, "<auto_unlock>invalid</auto_unlock>".into()),
                        }
                    }
                }
            }
            "/serverinfo" => (
                200,
                self.server_info(authenticated, q.contains_key("uniqueid"), local)?,
            ),
            "/pair"
                if authenticated
                    && q.get("phrase").map(String::as_str) == Some("pairchallenge") =>
            {
                (200, "<paired>1</paired>".into())
            }
            "/pair" => {
                eprintln!("Host /pair rejected with 403 ({peer:?})");
                (403, "<paired>0</paired>".into())
            }
            "/unpair" if authenticated => (200, String::new()),
            "/applist" if authenticated => {
                let mut body = String::new();
                let hdr = u8::from(self.video_support()?.hevc >= 3);
                for app in self.catalog.applications().iter() {
                    body.push_str(&format!("<App><IsHdrSupported>{hdr}</IsHdrSupported><AppTitle>{}</AppTitle><ID>{}</ID></App>", escape(&app.name), app.id));
                }
                (200, body)
            }
            "/appasset" if authenticated => {
                let bytes = self
                    .catalog
                    .artwork(q.get("appid").and_then(|s| app_catalog::parse_app_id(s).ok()));
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                let mut payload = Vec::with_capacity(head.len() + bytes.len());
                payload.extend_from_slice(head.as_bytes());
                payload.extend_from_slice(&bytes);
                stream.write_all(&payload)?;
                stream.flush()?;
                return Ok(());
            }
            "/applist" | "/appasset" | "/launch" | "/resume" | "/cancel" | "/unpair"
                if !authenticated =>
            {
                eprintln!("Host {path} rejected with 403: unauthenticated client ({peer:?})");
                status_message = Some("Client certificate is not authenticated".to_string());
                (403, "<error>unauthenticated</error>".into())
            }
            "/launch" | "/resume" => {
                let client = owner.context("unpaired launch")?;
                let resume = path == "/resume";
                let start = |output: Option<String>, shared: bool| {
                    let prepared_display = self.gate.is_some();
                    let allow_prepared_share = shared;
                    ensure!(self.identity.authorized(client)?, "pairing revoked");
                    let settings = self.catalog.current_video();
                    let settings = settings.as_ref();
                    let output = output.or_else(|| settings.output.as_deref().and_then(|name| {
                        display::configured_output(name).or_else(|| {
                            let can_activate = !prepared_display
                                && settings.display_preparation.is_some_and(|preparation| {
                                    preparation != engine_config::display_preparation::Preparation::Verify
                                });
                            can_activate.then(|| uuid::Uuid::parse_str(name).ok()).flatten()
                                .map(|id| id.braced().to_string())
                        })
                    }));
                    if resume {
                        return self.sessions.launch(
                            client,
                            None,
                            &q,
                            peer,
                            local,
                            output,
                            settings,
                            prepared_display,
                            allow_prepared_share,
                        );
                    }
                    let id = app_catalog::parse_app_id(q.get("appid").context("missing application ID")?)?;
                    let apps = self.catalog.applications();
                    let app = app_catalog::find_app(&apps, id)
                        .or_else(|| {
                            // Earlier Rust builds published Desktop without its box art.
                            (id == app_id::application_ids(b"Desktop", 0)[0])
                                .then(|| {
                                    apps.iter()
                                        .find(|app| app.name == "Desktop" && app.desktop_only)
                                })
                                .flatten()
                        })
                        .context("unknown application")?;
                    if env::var_os("PIULINK_PROFILE_LOCALAPPDATA").is_some()
                        && (!app.desktop_only
                            || !app.plan.command.trim().is_empty()
                            || !app.plan.prep.is_empty()
                            || !app.plan.detached.is_empty())
                    {
                        anyhow::bail!(
                            "External application commands are disabled in pre-login system mode"
                        );
                    }
                    self.sessions.launch(
                        client,
                        Some(app),
                        &q,
                        peer,
                        local,
                        output,
                        settings,
                        prepared_display,
                        allow_prepared_share,
                    )
                };
                let confirmed = match &self.gate {
                    Some(gate) => gate.launch_checked_with_share_diagnosed(
                        q.get("piulinkprepared"),
                        client,
                        peer,
                        q.get("mode"),
                        |output, shared| {
                            start(output, shared).and_then(|pending| {
                                pending.map(session::Launch::wait).transpose()
                            })
                        },
                    ),
                    None => Ok(
                        start(None, false).and_then(|pending| {
                            pending.map(session::Launch::wait).transpose()
                        }),
                    ),
                };
                let field = if resume { "resume" } else { "gamesession" };
                match confirmed {
                    Err(rejection) => {
                        eprintln!(
                            "Host {path} rejected with 403 ({}): {} ({peer:?})",
                            rejection.code(),
                            rejection.message()
                        );
                        status_message = Some(rejection.message().to_string());
                        (
                            403,
                            format!("<{field}>0</{field}><error>{}</error>", rejection.code()),
                        )
                    }
                    Ok(Ok(Some(port))) => (
                        200,
                        format!(
                            "<sessionUrl0>rtspenc://{}</sessionUrl0><{field}>1</{field}>",
                            local.with_port(port)
                        ),
                    ),
                    Ok(Ok(_)) => {
                        eprintln!("Host {path} failed with 503: session launch returned no RTSP port ({peer:?})");
                        (503, format!("<{field}>0</{field}>"))
                    }
                    Ok(Err(error)) if error.is::<audio_route::SilentOutputUnavailable>() => {
                        eprintln!("Host {path} failed with 503: silent audio output unavailable ({peer:?})");
                        status_message = Some(audio_route::NO_SILENT_OUTPUT.to_string());
                        (503, format!("<{field}>0</{field}>"))
                    }
                    Ok(Err(error)) => {
                        let detail = format!("{error:#}");
                        eprintln!("Host {path} failed with 400: {detail}");
                        if env::var_os("PIULINK_PROFILE_LOCALAPPDATA").is_none() {
                            if let Some(dir) = env::var_os("LOCALAPPDATA") {
                                let log_path = std::path::PathBuf::from(dir)
                                    .join("PiuLink")
                                    .join("RustHost")
                                    .join("last-launch-error.log");
                                write_launch_error_log(&log_path, &format!("{path} 400: {detail}\n"));
                            }
                        }
                        status_message = Some(detail);
                        (400, format!("<{field}>0</{field}>"))
                    }
                }
            }
            "/cancel" => {
                let client = owner.context("unpaired cancel")?;
                if !self.identity.authorized(client)? {
                    eprintln!("Host /cancel rejected with 403: pairing revoked ({peer:?})");
                    (403, String::new())
                } else {
                    let terminate_app = q
                        .get("terminateapp")
                        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
                    let session_id = q
                        .get("sessionid")
                        .or_else(|| q.get("piulinkprepared"))
                        .map(String::as_str);
                    let outcome = if terminate_app {
                        let has_launch_perm = self
                            .identity
                            .state()
                            .ok()
                            .and_then(|state| {
                                crate::paired_clients::has_perm(
                                    &state,
                                    client,
                                    crate::paired_clients::Perm::LAUNCH,
                                )
                                .ok()
                            })
                            .unwrap_or(false);
                        if has_launch_perm || self.sessions.is_sole_active_primary(client) {
                            self.sessions.cancel_any(Duration::from_secs(8))
                        } else {
                            session::CancelOutcome::NotOwner
                        }
                    } else {
                        self.sessions
                            .cancel_caller(client, session_id, Duration::from_secs(8))
                    };
                    match outcome {
                        session::CancelOutcome::Finished => (200, "<cancel>1</cancel>".into()),
                        session::CancelOutcome::StillStopping => {
                            eprintln!("Host /cancel returned 503: session still stopping ({peer:?})");
                            (503, "<cancel>0</cancel><cancelpending>1</cancelpending>".into())
                        }
                        session::CancelOutcome::NotOwner => (403, String::new()),
                    }
                }
            }
            _ => (404, String::new()),
        };
        let status = status_message.map_or_else(String::new, |message| format!(" status_message=\"{}\"", escape(&message).replace('"', "&quot;")));
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"{code}\"{status}>{body}</root>"
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            xml.len(),
            xml
        );
        stream.write_all(response.as_bytes())?;
        stream.flush()?;
        Ok(())
    }

    pub(crate) fn serve(&self, socket: TcpStream, secure: bool) -> Result<()> {
        let peer = HostAddress::from(socket.peer_addr()?);
        let local = HostAddress::from(socket.local_addr()?);
        let _ = socket.set_nodelay(true);
        socket.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut deadline_sock = DeadlineStream::new(
            socket,
            Instant::now() + Duration::from_secs(10),
            Some(Duration::from_secs(PRE_HEADER_IDLE_SECS)),
        );
        if !secure {
            let res = self.request(&mut deadline_sock, peer, local, None);
            thread::sleep(Duration::from_millis(25));
            let _ = deadline_sock.get_ref().shutdown(std::net::Shutdown::Write);
            let _ = deadline_sock
                .get_ref()
                .set_read_timeout(Some(Duration::from_millis(250)));
            let _ = deadline_sock.get_mut().read(&mut [0u8; 64]);
            return res;
        }
        let (tls, paired) = self.identity.tls()?;
        let mut conn = ServerConnection::new(tls)?;
        while conn.is_handshaking() {
            let (rd, wr) = conn.complete_io(&mut deadline_sock)?;
            if rd == 0 && wr == 0 && conn.is_handshaking() {
                anyhow::bail!("TLS handshake EOF");
            }
        }
        let certificate = conn
            .peer_certificates()
            .and_then(|c| c.first())
            .context("missing client certificate")?;
        ensure!(paired.contains(certificate), "client certificate is not paired");
        let owner = certificate.as_ref().to_vec();
        deadline_sock.set_deadline(Instant::now() + Duration::from_secs(10));
        let mut tls_stream = StreamOwned::new(conn, deadline_sock);
        self.request(&mut tls_stream, peer, local, Some(&owner))?;
        tls_stream.conn.send_close_notify();
        tls_stream.flush()?;
        thread::sleep(Duration::from_millis(25));
        let _ = tls_stream.sock.get_ref().shutdown(std::net::Shutdown::Write);
        let _ = tls_stream
            .sock
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(250)));
        let _ = tls_stream.sock.get_mut().read(&mut [0u8; 64]);
        Ok(())
    }

    pub(crate) fn shutdown(&self, mut status: i32) -> ! {
        // Service-stop, management restart, and listener failure can arrive together.
        static SHUTDOWN: Mutex<()> = Mutex::new(());
        let _shutdown = SHUTDOWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        for upnp in &self.upnp {
            upnp.request_stop();
        }
        let discovery = self.begin_discovery_shutdown();
        self.sessions.shutdown();
        drop(discovery);
        for upnp in &self.upnp {
            upnp.stop();
        }
        let display = if self.gate.is_none() {
            display_modes::recover_pending()
        } else {
            Ok(())
        };
        if self.gate.is_none() {
            release_leased_owned_vdd(self.owned_vdd.as_ref());
        }
        if let Err(error) = audio_route::recover_on_start()
            .and(audio_route::recover_display_context()) {
            eprintln!("Audio restoration at service stop: {error}");
            status = 1;
        }
        if let Err(error) = stream_mouse_keys::recover() {
            eprintln!("Mouse Keys restoration at service stop: {error:#}");
            status = 1;
        }
        if let Err(error) = display {
            eprintln!("Display restoration at service stop: {error:#}");
            status = 1;
        }
        if let Err(error) = self.sessions.restore_nvidia() {
            eprintln!("NVIDIA global profile restoration at service stop: {error:#}");
            status = 1;
        }
        self.sessions.diagnostics().flush(std::time::Duration::from_millis(500));
        std::process::exit(status);
    }

    fn begin_discovery_shutdown(&self) -> Option<mdns::Publisher> {
        let publisher = self
            .discovery
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(publisher) = &publisher {
            publisher.request_stop();
        }
        publisher
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn is_reparse_metadata(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

fn write_launch_error_log(path: &std::path::Path, entry: &str) {
    const MAX_LOG_BYTES: u64 = 64 * 1024;
    const MAX_ENTRY_BYTES: usize = 4096;
    if let Some(parent) = path.parent() {
        if let Ok(meta) = std::fs::symlink_metadata(parent) {
            if meta.file_type().is_symlink() || is_reparse_metadata(&meta) {
                return;
            }
        }
    }
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || is_reparse_metadata(&meta) {
            return;
        }
        if meta.len() >= MAX_LOG_BYTES {
            let rotated = path.with_extension("log.old");
            let _ = std::fs::rename(path, rotated);
        }
    }
    let truncated = if entry.len() > MAX_ENTRY_BYTES {
        let mut end = MAX_ENTRY_BYTES;
        while !entry.is_char_boundary(end) {
            end -= 1;
        }
        &entry[..end]
    } else {
        entry
    };
    let _ = std::fs::write(path, truncated);
}
