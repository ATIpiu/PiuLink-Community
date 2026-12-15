use super::*;

impl Host {
    pub(super) fn companion_request(
        &self,
        stream: &mut StreamOwned<ServerConnection, TcpStream>,
        channel: Channel,
        certificate: &[u8],
        deadline: Instant,
    ) -> Result<()> {
        let request =
            match read_companion_request(&mut DeadlineReader { stream, deadline }, deadline) {
                Ok(request) => request,
                Err(error) => {
                    return companion_reply(
                        stream,
                        error.status,
                        json!({"error": error.code}),
                        None,
                    );
                }
            };
        if let Some(session) = request.microphone_session {
            return self.microphone_request(stream, channel, certificate, session);
        }
        let (status, body) = self.companion_response(&request, channel, certificate)?;
        let allow = (status == 405).then_some(
            if matches!(request.path.as_str(), "/v1/displays" | MICROPHONE_PATH) {
                "GET"
            } else {
                "POST"
            },
        );
        companion_reply(stream, status, body, allow)
    }

    pub(super) fn microphone_token(
        &self,
        certificate: &[u8],
        channel: Channel,
        session: Uuid,
    ) -> Option<Arc<AtomicBool>> {
        let _access = self.access.lock().unwrap();
        if self.stopped.load(Ordering::Acquire)
            || !self.admitted(certificate).unwrap_or(false)
            || (channel.route == ChannelRoute::Tunnel && !self.authority.route_enabled(channel))
        {
            return None;
        }
        self.sessions
            .prepared_session_token(certificate, channel, session)
    }

    pub(super) fn microphone_request(
        &self,
        stream: &mut StreamOwned<ServerConnection, TcpStream>,
        channel: Channel,
        certificate: &[u8],
        session: Uuid,
    ) -> Result<()> {
        let reject = |stream: &mut StreamOwned<ServerConnection, TcpStream>, status, error| {
            companion_reply(stream, status, json!({"error": error}), None)
        };
        let Some(token) = self.microphone_token(certificate, channel, session) else {
            return reject(stream, 403, "microphone_session_inactive");
        };
        let Some(device) = &self.microphone else {
            return reject(stream, 503, "virtual_microphone_unavailable");
        };
        let Some(_connection) = device.claim() else {
            return reject(stream, 409, "microphone_busy");
        };
        let mut output = match microphone::Output::open(
            &device.helper,
            &device.uid,
            &device.name,
            device.default_input_route.as_deref(),
        ) {
            Ok(output) => output,
            Err(error) => {
                eprintln!("Virtual microphone open failed: {error:#}");
                return reject(stream, 503, "virtual_microphone_unavailable");
            }
        };
        let current = || {
            !token.load(Ordering::Acquire)
                && self
                    .microphone_token(certificate, channel, session)
                    .is_some_and(|current| Arc::ptr_eq(&token, &current))
        };
        if !current() {
            return reject(stream, 403, "microphone_session_inactive");
        }
        stream.sock.set_nodelay(true)?;
        stream.sock.set_read_timeout(Some(MICROPHONE_POLL))?;
        stream.sock.set_write_timeout(Some(MICROPHONE_POLL))?;
        microphone_upgrade(stream, output.name())?;
        device.active.store(true, Ordering::Release);
        // Errors after the 101 must close the upgraded channel without
        // writing a JSON response into the PCM transport.
        if let Err(error) = microphone::stream(stream, &mut output, current) {
            eprintln!("Virtual microphone stream ended with error: {error:#}");
        }
        Ok(())
    }

    pub(super) fn companion_response(
        &self,
        request: &CompanionRequest,
        channel: Channel,
        certificate: &[u8],
    ) -> Result<(u16, Value)> {
        let mut access = self.access.lock().unwrap();
        let protected = self.authority.enabled();
        if !self.admitted(certificate)? {
            return Ok((403, json!({"error": "device_not_paired"})));
        }
        if !self.authority.route_enabled(channel) {
            return Ok((403, json!({"error": "device_authorization_required"})));
        }
        let fallback = self.sessions.configured_display();
        let response = match (request.method.as_str(), request.path.as_str()) {
            ("POST", transfer_peers::PAIR_PATH) => {
                self.file_pair(request, channel, certificate, &access)
            }
            ("POST", INPUT_STATUS_PATH) => {
                return Ok(self.input_status(&request.body, channel, certificate, access));
            }
            ("POST", displays::SESSION_PATH) => {
                return self.session_displays(&request.body, channel, certificate, access);
            }
            ("POST", clipboard::PATH) => {
                let Some(helper) = &self.clipboard else {
                    return Ok((404, json!({"error": "unsupported"})));
                };
                let Some(command) = clipboard::Request::parse(&request.body) else {
                    return Ok((400, json!({"error": "invalid_clipboard"})));
                };
                let Some(token) = self
                    .sessions
                    .prepared_session_token(certificate, channel, command.id)
                else {
                    return Ok((403, json!({"error": "session_required"})));
                };
                drop(access);
                let exchange = clipboard::exchange(helper, &command, &token);
                if !self
                    .microphone_token(certificate, channel, command.id)
                    .is_some_and(|current| Arc::ptr_eq(&token, &current))
                {
                    return Ok((403, json!({"error": "session_required"})));
                }
                match exchange {
                    Ok(Some(snapshot)) => (200, serde_json::to_value(snapshot)?),
                    Ok(None) => (409, json!({"error": "clipboard_busy"})),
                    Err(error) => {
                        eprintln!("Clipboard exchange failed: {error:#}");
                        (503, json!({"error": "clipboard_unavailable"}))
                    }
                }
            }
            ("GET", "/v1/displays") => {
                drop(access);
                match self.capture_inventory() {
                    Ok(inventory) => {
                        let selected = self.sessions.active_display().or(fallback);
                        (200, inventory.response(&self.identity.id, selected))
                    }
                    Err(error) => {
                        eprintln!("Display inventory unavailable: {error}");
                        (503, json!({"error": "display_inventory_unavailable"}))
                    }
                }
            }
            ("POST", "/v1/displays/select") => {
                drop(access);
                self.sessions.drain_stopping();
                if !self.sessions.can_prepare_for(certificate) {
                    return Ok((409, json!({"error": "stream_active", "retrySamePermit": protected})));
                }
                let inventory = match self.capture_inventory() {
                    Ok(inventory) => inventory,
                    Err(error) => {
                        eprintln!("Display inventory unavailable: {error}");
                        return Ok((503, json!({"error": "display_inventory_unavailable"})));
                    }
                };
                let prepared = match inventory.selection(&request.body, fallback) {
                    Ok(prepared) => prepared,
                    Err(error) => return Ok((error.status, json!({"error": error.code}))),
                };
                let mut access = self.access.lock().unwrap();
                if !self.admitted(certificate)? {
                    return Ok((403, json!({"error": "device_authorization_required"})));
                }
                if !self.sessions.can_prepare_for(certificate) {
                    return Ok((409, json!({"error": "stream_active", "retrySamePermit": protected})));
                }
                if !access.can_prepare(prepared.request, channel, prepared.display) {
                    return Ok((
                        409,
                        json!({"error": "display_preparing", "retrySamePermit": protected}),
                    ));
                }
                let already_prepared = access.pending_display.as_ref().is_some_and(|lease| {
                    lease.request == prepared.request
                        && lease.display == prepared.display
                        && lease.matches_channel(channel)
                });
                if !already_prepared {
                    let authorized = match prepared.permit.as_ref() {
                        Some(permit) if protected => {
                            self.authority.reserve(permit, channel, prepared.request)
                                && self.authority.consume(permit, channel, prepared.request)
                        }
                        None => !protected,
                        _ => false,
                    };
                    if !authorized {
                        return Ok((403, json!({"error": "device_authorization_required"})));
                    }
                    access.prepare(prepared.request, channel, prepared.display);
                }
                (
                    200,
                    json!({"status": "ready", "requestId": prepared.request.to_string()}),
                )
            }
            ("POST", "/v1/displays/lease") => match displays::abort_request(&request.body) {
                Ok(id) if access.abort(id, channel) => (200, json!({"status": "accepted"})),
                Ok(_) => (409, json!({"status": "conflict"})),
                Err(error) => (error.status, json!({"error": error.code})),
            },
            (
                _,
                "/v1/displays"
                | "/v1/displays/select"
                | "/v1/displays/lease"
                | clipboard::PATH
                | INPUT_STATUS_PATH
                | displays::SESSION_PATH
                | MICROPHONE_PATH
                | transfer_peers::PAIR_PATH,
            ) => (405, json!({"error": "method_not_allowed"})),
            _ => (404, json!({"error": "unsupported"})),
        };
        Ok(response)
    }

    pub(super) fn input_status(
        &self,
        body: &[u8],
        channel: Channel,
        certificate: &[u8],
        access: MutexGuard<'_, AccessState>,
    ) -> (u16, Value) {
        let Some((id, action)) = InputStatusRequest::parse(body) else {
            return (400, json!({"error": "invalid_request"}));
        };
        if matches!(action, InputStatusAction::VirtualMicrophoneUse) {
            let Some(token) = self
                .sessions
                .prepared_session_token(certificate, channel, id)
            else {
                return (403, json!({"error": "session_required"}));
            };
            drop(access);
            let usage = self.microphone.as_ref().and_then(RemoteMicrophone::supported_use);
            return if self
                .microphone_token(certificate, channel, id)
                .is_some_and(|current| Arc::ptr_eq(&token, &current))
            {
                (200, json!({"supported": usage.is_some(), "active": usage.unwrap_or(false)}))
            } else {
                (403, json!({"error": "session_required"}))
            };
        }
        let Some((display, token)) = self
            .sessions
            .prepared_session_display(certificate, channel, id)
        else {
            return (403, json!({"error": "session_required"}));
        };
        drop(access);
        let status = action.probe(display);
        if !self
            .microphone_token(certificate, channel, id)
            .is_some_and(|current| Arc::ptr_eq(&token, &current))
        {
            return (403, json!({"error": "session_required"}));
        }
        match status {
            Some(status) => (200, status),
            None => (503, json!({"error": "input_unavailable"})),
        }
    }
}

pub(super) struct DeadlineReader<'a> {
    pub(super) stream: &'a mut StreamOwned<ServerConnection, TcpStream>,
    pub(super) deadline: Instant,
}

impl Read for DeadlineReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream
            .sock
            .set_read_timeout(Some(remaining.min(Duration::from_secs(2))))?;
        self.stream.read(buffer)
    }
}

pub(super) struct CompanionRequest {
    pub(super) method: String,
    pub(super) path: String,
    pub(super) body: Zeroizing<Vec<u8>>,
    pub(super) microphone_session: Option<Uuid>,
}

pub(super) struct RequestRejection {
    pub(super) status: u16,
    pub(super) code: &'static str,
}

pub(super) fn read_companion_request(
    stream: &mut impl Read,
    deadline: Instant,
) -> std::result::Result<CompanionRequest, RequestRejection> {
    let bad_request = || RequestRejection {
        status: 400,
        code: "invalid_request",
    };
    let mut wire = Zeroizing::new(Vec::with_capacity(1024));
    let mut buffer = Zeroizing::new([0; 1024]);
    let mut search = 0;
    let head_end = loop {
        if let Some(end) = wire[search..]
            .windows(4)
            .position(|bytes| bytes == b"\r\n\r\n")
        {
            break search + end + 4;
        }
        search = wire.len().saturating_sub(3);
        let left = COMPANION_HEADER_LIMIT - wire.len();
        if left == 0 {
            return Err(RequestRejection {
                status: 431,
                code: "headers_too_large",
            });
        }
        let capacity = left.min(buffer.len());
        let count = read_companion_bytes(stream, &mut buffer[..capacity], deadline)?;
        wire.extend_from_slice(&buffer[..count]);
    };

    let mut fields = [httparse::EMPTY_HEADER; 48];
    let mut request = httparse::Request::new(&mut fields);
    match request.parse(&wire[..head_end]).map_err(|_| bad_request())? {
        httparse::Status::Complete(parsed) if parsed == head_end => {}
        _ => return Err(bad_request()),
    }
    let method = request.method.ok_or_else(bad_request)?.to_owned();
    let path = request.path.ok_or_else(bad_request)?.to_owned();
    if method == "GET" && path == MICROPHONE_PATH {
        let microphone_session =
            parse_microphone_upgrade(request.version, request.headers, wire.len() == head_end)
                .ok_or(RequestRejection {
                    status: 400,
                    code: "invalid_microphone_request",
                })?;
        return Ok(CompanionRequest {
            method,
            path,
            body: Zeroizing::new(Vec::new()),
            microphone_session: Some(microphone_session),
        });
    }
    let mut content_length = None;
    for header in request.headers {
        if header.name.eq_ignore_ascii_case("Transfer-Encoding") {
            return Err(bad_request());
        }
        if header.name.eq_ignore_ascii_case("Content-Length") {
            if content_length.is_some() {
                return Err(bad_request());
            }
            let value = std::str::from_utf8(header.value)
                .map_err(|_| bad_request())?
                .trim();
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(bad_request());
            }
            content_length = Some(value.parse::<usize>().map_err(|_| bad_request())?);
        }
    }
    let clipboard_post = method == "POST" && path == clipboard::PATH;
    if method == "POST" {
        let limit = match path.as_str() {
            INPUT_STATUS_PATH => Some(INPUT_STATUS_BODY_LIMIT),
            displays::SESSION_PATH => Some(displays::SESSION_BODY_LIMIT),
            _ => None,
        };
        if limit.is_some_and(|max| !content_length.is_some_and(|size| (2..=max).contains(&size))) {
            return Err(bad_request());
        }
    }
    if clipboard_post
        && !content_length.is_some_and(|size| (2..=clipboard::MAX_JSON).contains(&size))
    {
        return Err(RequestRejection {
            status: 400,
            code: "invalid_clipboard",
        });
    }
    if method == "POST" && content_length.is_none() {
        return Err(RequestRejection {
            status: 411,
            code: "content_length_required",
        });
    }
    let length = content_length.unwrap_or(0);
    if !clipboard_post && length > COMPANION_BODY_LIMIT {
        return Err(RequestRejection {
            status: 413,
            code: "body_too_large",
        });
    }
    let mut body = Zeroizing::new(wire.split_off(head_end));
    if body.len() > length || (method != "POST" && length != 0) {
        return Err(bad_request());
    }
    while body.len() < length {
        let capacity = (length - body.len()).min(buffer.len());
        let count = read_companion_bytes(stream, &mut buffer[..capacity], deadline)?;
        body.extend_from_slice(&buffer[..count]);
    }
    Ok(CompanionRequest {
        method,
        path,
        body,
        microphone_session: None,
    })
}

pub(super) fn parse_microphone_upgrade(
    version: Option<u8>,
    headers: &[httparse::Header<'_>],
    no_body: bool,
) -> Option<Uuid> {
    if version != Some(1) || !no_body {
        return None;
    }
    let matching = |name: &'static str| {
        headers
            .iter()
            .filter(move |header| header.name.eq_ignore_ascii_case(name))
            .map(|header| header.value)
    };
    let is_unique = |name| {
        let mut values = matching(name);
        let value = values.next()?;
        values.next().is_none().then_some(value)
    };
    let mut length = matching("Content-Length");
    if matching("Transfer-Encoding").next().is_some()
        || length.next().is_some_and(|size| size != b"0")
        || length.next().is_some()
        || is_unique("Upgrade")? != MICROPHONE_UPGRADE.as_bytes()
        || !is_unique("Connection")?.eq_ignore_ascii_case(b"Upgrade")
    {
        return None;
    }
    let session = std::str::from_utf8(is_unique("X-PiuLink-Session")?).ok()?;
    (session.len() == 36)
        .then(|| Uuid::parse_str(session).ok())
        .flatten()
}

pub(super) fn microphone_upgrade(stream: &mut impl Write, name: &str) -> io::Result<()> {
    let input = BASE64.encode(name.as_bytes());
    write!(
        stream,
        "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: {MICROPHONE_UPGRADE}\r\nX-PiuLink-Input: {input}\r\n\r\n"
    )?;
    stream.flush()
}

pub(super) fn read_companion_bytes(
    stream: &mut impl Read,
    buffer: &mut [u8],
    deadline: Instant,
) -> std::result::Result<usize, RequestRejection> {
    let timed_out = || RequestRejection {
        status: 408,
        code: "request_timeout",
    };
    loop {
        if Instant::now() >= deadline {
            return Err(timed_out());
        }
        match stream.read(buffer) {
            Ok(count) if count != 0 => return Ok(count),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Err(timed_out());
            }
            _ => {
                return Err(RequestRejection {
                    status: 400,
                    code: "invalid_request",
                });
            }
        }
    }
}

pub(super) fn companion_reply(
    stream: &mut impl Write,
    status: u16,
    response: Value,
    allow: Option<&str>,
) -> Result<()> {
    let reason = match status {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Bad Request",
    };
    let body = Zeroizing::new(serde_json::to_vec(&response)?);
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        body.len()
    )?;
    if let Some(method) = allow {
        write!(stream, "Allow: {method}\r\n")?;
    }
    stream.write_all(b"\r\n")?;
    stream.write_all(&body)?;
    stream.flush()?;
    Ok(())
}
