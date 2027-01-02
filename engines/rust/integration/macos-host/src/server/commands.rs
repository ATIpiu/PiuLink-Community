use super::*;

impl Host {
    pub(super) fn commands(self: &Arc<Self>, diagnostics: DiagnosticsReadiness) {
        for line in io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let line = Zeroizing::new(line);
            if line.trim() == "quit" {
                break;
            }
            let mut parts = line.split_ascii_whitespace();
            match parts.next() {
                Some("diagnostics") => {
                    if let Some(request) = parts.next().filter(|id| valid_command_id(id)) {
                        let reply = if parts.next().is_none() {
                            self.diagnostics(&diagnostics)
                        } else {
                            json!({"ok": false, "error": "invalid_request"})
                        };
                        println!("Diagnostics reply {request} {reply}");
                    }
                }
                Some(command @ ("file-peers" | "file-send" | "file-send-cancel")) => {
                    if let Some(id) = parts.next().filter(|id| valid_command_id(id)) {
                        match Uuid::parse_str(id) {
                            Ok(request_id) => {
                                let payload = command_payload(&line, command, id);
                                self.file_command(command, request_id, payload);
                            }
                            Err(_) => {
                                println!(
                                    "File reply {id} {}",
                                    json!({"ok": false, "status": 400, "error": "invalid_command_id"})
                                );
                            }
                        }
                    }
                }
                Some(
                    command @ ("file-tunnel-open" | "file-tunnel-register" | "file-tunnel-remove"),
                ) => {
                    if let Some(request) = parts.next().filter(|id| valid_command_id(id)) {
                        let payload = command_payload(&line, command, request);
                        let reply = match self.file_tunnel_command(command, payload) {
                            Ok(Some(port)) => json!({"ok": true, "port": port}),
                            Ok(None) => json!({"ok": true}),
                            Err(error) => json!({"ok": false, "error": error}),
                        };
                        println!("File tunnel reply {request} {reply}");
                    }
                }
                Some(command @ ("devices" | "unpair" | "unpair-all" | "device-enabled")) => {
                    if let Some(request) = parts.next().filter(|id| valid_command_id(id)) {
                        let result = self.device_command(command, parts);
                        let reply = match result {
                            Ok(devices) => json!({"ok": true, "devices": devices}),
                            Err(error) => json!({"ok": false, "error": error.to_string()}),
                        };
                        println!("Device reply {request} {reply}");
                        if self.revocation_pending.load(Ordering::Acquire) {
                            let _ = io::stdout().flush();
                            break;
                        }
                    }
                }
                Some(
                    command @ ("session" | "disconnect-session" | "release-session"
                    | "session-guardian"),
                ) => {
                    if let Some(request) = parts.next().filter(|id| valid_command_id(id)) {
                        let reply = self.session_command(command, parts);
                        println!("Session reply {request} {reply}");
                    }
                }
                Some("super-screen-isolate") => {
                    if let Some(request) = parts.next().filter(|id| valid_command_id(id)) {
                        let reply = self.super_screen_isolate_command(parts);
                        println!("Super screen isolate reply {request} {reply}");
                    }
                }
                Some("switch-display") => {
                    if let Some(request) = parts.next().filter(|id| valid_command_id(id)) {
                        self.switch_display_command(request, parts);
                    }
                }
                Some(command @ ("virtual-list" | "virtual-create" | "virtual-remove")) => {
                    if let Some(request) = parts.next().filter(|id| valid_command_id(id)) {
                        let reply = self.virtual_display_command(command, parts);
                        println!("Virtual displays reply {request} {reply}");
                    }
                }
                Some("microphone-status") => {
                    if let Some(request) = parts.next().filter(|id| valid_command_id(id)) {
                        let reply = if parts.next().is_none() {
                            self.microphone_status()
                        } else {
                            json!({"ok": false, "error": "invalid_request"})
                        };
                        println!("Microphone status reply {request} {reply}");
                    }
                }
                Some(command @ ("input-access" | "input-access-request")) => {
                    if let Some(request) = parts.next().filter(|id| valid_command_id(id)) {
                        if parts.next().is_some() {
                            println!(
                                "Input access reply {request} {}",
                                json!({"ok": false, "allowed": false, "error": "Unexpected input access arguments"})
                            );
                        } else if command == "input-access-request" {
                            request_input_access(request);
                        } else {
                            reply_input_access(request, false);
                        }
                    }
                }
                Some("gamepad-status") => {
                    if let Some(request) = parts.next().filter(|id| valid_command_id(id)) {
                        let valid = parts.next().is_none();
                        let reply = json!({"ok": valid, "authorized": valid && crate::gamepad_native::authorized()});
                        println!("Gamepad status reply {request} {reply}");
                    }
                }
                Some(command @ ("apps" | "publish-app" | "unpublish-app")) => {
                    if let Some(request) = parts.next().filter(|id| valid_command_id(id)) {
                        let payload = command_payload(&line, command, request);
                        let reply = match self.app_command(command, payload) {
                            Ok(apps) => json!({"ok": true, "apps": apps}),
                            Err(error) => json!({"ok": false, "error": error.to_string()}),
                        };
                        println!("App reply {request} {reply}");
                    }
                }
                Some(
                    command @ ("device-access"
                    | "device-access-set"
                    | "device-access-reveal-password"
                    | "device-access-verify-password"
                    | "device-access-decide"
                    | "device-access-grant-trust"
                    | "device-access-revoke-trust"
                    | "rotate-temp-password"
                    | "set-temp-password"
                    | "set-temp-password-rotation"),
                ) => {
                    if let Some(request) = parts.next().filter(|id| valid_command_id(id)) {
                        let payload = command_payload(&line, command, request);
                        let reply = match self.device_access_command(command, payload) {
                            Ok(settings) => json!({"ok": true, "settings": settings}),
                            Err(error) => json!({"ok": false, "error": error.to_string()}),
                        };
                        println!("Device access reply {request} {reply}");
                    }
                }
                Some(
                    command @ ("invite-create" | "invite-list" | "invite-renew" | "invite-revoke"),
                ) => {
                    if let Some(request) = parts.next().filter(|id| valid_command_id(id)) {
                        let payload = command_payload(&line, command, request);
                        let reply = self.invitation_command(command, payload).unwrap_or_else(
                            |error| json!({"ok": false, "error": error.to_string()}),
                        );
                        println!("Invite reply {request} {reply}");
                    }
                }
                _ => {}
            }
        }
        if let Some(files) = &self.files {
            for job in files.jobs.lock().unwrap_or_else(|e| e.into_inner()).values() {
                job.store(true, Ordering::Release);
            }
        }
        self.stopped.store(true, Ordering::Release);
    }

    pub(super) fn diagnostics(&self, readiness: &DiagnosticsReadiness) -> Value {
        let Some(host_id) = readiness.host_id else {
            return json!({"ok": false, "error": "invalid_host_identity"});
        };
        let tunnel_companion = {
            let access = self.access.lock().unwrap_or_else(|e| e.into_inner());
            access
                .tunnel_listener
                .as_ref()
                .filter(|_| self.authority.tunnel_active())
                .and_then(|listener| listener.local_addr().ok())
                .map(|address| address.port())
        };
        json!({
            "ok": true,
            "hostId": host_id.to_string(),
            "listeners": {
                "http": readiness.http,
                "https": readiness.https,
                "companion": readiness.companion,
                "fileTransfer": readiness.file_transfer,
                "tunnelCompanion": tunnel_companion,
            },
            "features": {
                "discovery": readiness.discovery,
                "deviceAccess": self.authority.enabled(),
                "clipboard": self.clipboard.is_some(),
                "microphone": self.microphone.get().is_some(),
                "virtualDisplays": self.virtual_displays.lock().unwrap_or_else(|e| e.into_inner()).available(),
                "superScreenIsolate": self.super_screen_isolate_enabled(),
                "gamepad": crate::gamepad_native::authorized(),
                "hevc": self.sessions.codecs().hevc >= 2,
                "inputAllowed": Input::has_access(),
            },
        })
    }

    pub(super) fn microphone_status(&self) -> Value {
        let device = self.ready_microphone();
        json!({
            "ok": true,
            "enabled": device.is_some(),
            "deviceId": device.map(|device| device.uid.as_str()),
            "deviceName": device.map(|device| device.name.as_str()),
            "active": device.is_some_and(|device| device.active.load(Ordering::Acquire)),
        })
    }

    pub(super) fn capture_inventory(&self) -> Result<Inventory> {
        self.sessions.wake_display_if_interactive();
        let mut inventory = Inventory::read(self.sessions.capture_path())?;
        let owned: Vec<_> = self
            .virtual_displays
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .displays()
            .into_iter()
            .map(|display| display.id)
            .collect();
        inventory.mark_virtual(&owned);
        Ok(inventory)
    }

    pub(super) fn virtual_display_command<'a>(
        &self,
        command: &str,
        mut parts: impl Iterator<Item = &'a str>,
    ) -> Value {
        let args = [parts.next(), parts.next(), parts.next()];
        let extra = parts.next();
        let number = |value: Option<&str>| value.and_then(|value| value.parse::<u32>().ok());
        let result = match (command, args, extra) {
            ("virtual-list", [None, None, None], None) => Ok(()),
            ("virtual-create", args, None) => match args.map(number) {
                [Some(width), Some(height), Some(fps)] => self
                    .virtual_displays
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .create(width, height, fps),
                _ => Err("invalid_request"),
            },
            ("virtual-remove", [Some(id), None, None], None) => {
                match number(Some(id)).filter(|id| *id != 0) {
                    Some(id) => self.remove_virtual_display(id),
                    None => Err("invalid_request"),
                }
            }
            _ => Err("invalid_request"),
        };
        let mut virtuals = self.virtual_displays.lock().unwrap_or_else(|e| e.into_inner());
        let reason = virtuals.unavailable_reason();
        let available = reason.is_none();
        let displays = virtuals.displays();
        match result {
            Ok(()) => {
                json!({"ok":true, "available":available, "reason":reason, "displays":displays})
            }
            Err(error) => {
                json!({"ok":false, "available":available, "reason":reason, "displays":displays, "error":error})
            }
        }
    }

    pub(super) fn remove_virtual_display(&self, id: u32) -> std::result::Result<(), &'static str> {
        let detached = {
            let mut access = self.access.lock().unwrap_or_else(|e| e.into_inner());
            access.expire();
            if access
                .pending_display
                .as_ref()
                .is_some_and(|lease| lease.display == id)
            {
                return Err("display_in_use");
            }
            self.sessions
                .remove_virtual_if_unused(&self.virtual_displays, id, None)?
        };
        drop(detached);
        Ok(())
    }

    pub(super) fn device_access_command(&self, command: &str, payload: &str) -> Result<Value> {
        if command == "device-access-verify-password" {
            ensure!(payload.len() <= 1024, "Invalid password request");
            #[derive(Deserialize)]
            struct PasswordCheck {
                password: String,
            }
            let check: PasswordCheck = serde_json::from_str(payload)
                .map_err(|_| anyhow::anyhow!("请输入本机连接密码"))?;
            let candidate = Zeroizing::new(check.password);
            self.authority
                .verify_local_password(&candidate)
                .map_err(|message| anyhow::anyhow!(message))?;
            return Ok(json!({
                "enabled": true,
                "hasPassword": self.authority.has_password(),
                "hostFingerprint": self.authority.host_pin(),
                "remoteCode": derive_remote_code(&self.identity.id),
                "tempPassword": self.authority.temp_password().as_str(),
                "tempPasswordRotationMode": self.authority.temp_password_rotation_mode().as_str(),
                "tempPasswordRotationMinutes": self.authority.temp_password_rotation_minutes(),
                "trustedDevices": self.authority.trusted_devices(),
            }));
        }
        let mut access = self.access.lock().unwrap_or_else(|e| e.into_inner());
        match command {
            "device-access" if payload.is_empty() => (),
            "rotate-temp-password" if payload.is_empty() => {
                let _ = self.authority.rotate_temp_password();
            }
            "set-temp-password" => {
                ensure!(payload.len() <= 512, "Invalid temp password payload");
                #[derive(Deserialize)]
                struct TempPwPayload {
                    password: String,
                }
                let parsed: TempPwPayload = serde_json::from_str(payload)
                    .map_err(|_| anyhow::anyhow!("Invalid temp password payload"))?;
                let _ = self.authority.set_temp_password(&parsed.password)?;
            }
            "set-temp-password-rotation" => {
                ensure!(payload.len() <= 512, "Invalid temp password rotation payload");
                #[derive(Deserialize)]
                struct TempPwRotationPayload {
                    mode: String,
                    #[serde(default)]
                    minutes: Option<u32>,
                }
                let parsed: TempPwRotationPayload = serde_json::from_str(payload)
                    .map_err(|_| anyhow::anyhow!("Invalid temp password rotation payload"))?;
                let mode = crate::device_access::authority::TempPasswordRotationMode::parse(&parsed.mode)
                    .ok_or_else(|| anyhow::anyhow!("无效的临时密码切换策略"))?;
                self.authority.set_temp_password_rotation(mode, parsed.minutes)?;
            }
            "device-access-reveal-password" if payload.is_empty() => {
                let current = self.authority.current_password();
                return Ok(json!({"currentPassword": current.as_deref()}));
            }
            "device-access-set" => {
                ensure!(payload.len() <= 4096, "Invalid device access settings");
                let settings: DeviceAccessSettings = serde_json::from_str(payload)
                    .map_err(|_| anyhow::anyhow!("Invalid device access settings"))?;
                ensure!(settings.enabled, "device access is always enabled");
                let password = settings.password.map(Zeroizing::new);
                let changed = password.is_some();
                let password = password.as_ref().map(|value| value.as_str());
                self.authority.configure(true, password)?;
                if changed {
                    access.pending_display = None;
                    access.invitation = None;
                    access.close_tunnel();
                    if let Some(approval) = &mut access.approval {
                        approval.sender.take();
                    }
                }
            }
            "device-access-grant-trust" => {
                if let Err(err) = self.authority.grant_trust(payload) {
                    let state = self.identity.state()?;
                    let trimmed = payload.trim();
                    if let Some((name, cert)) = paired_clients::find_by_uuid(&state, trimmed)? {
                        let cert_hash: [u8; 32] = Sha256::digest(cert.as_ref()).into();
                        self.authority.grant_trust_for_paired(cert_hash, &name)?;
                    } else if let Some((name, cert)) =
                        self.find_paired_by_fingerprint(&state, trimmed)?
                    {
                        let cert_hash: [u8; 32] = Sha256::digest(cert.as_ref()).into();
                        self.authority.grant_trust_for_paired(cert_hash, &name)?;
                    } else {
                        return Err(err);
                    }
                }
            }
            "device-access-revoke-trust" => {
                let owner = self.authority.revoke_trust(payload)?;
                access.pending_display.take_if(|lease| lease.owner == owner);
                if let Some(approval) = access
                    .approval
                    .as_mut()
                    .filter(|approval| approval.owner == owner)
                {
                    approval.sender.take();
                }
            }
            "device-access-decide" => {
                let mut fields = payload.split_ascii_whitespace();
                let id = fields
                    .next()
                    .filter(|id| valid_command_id(id))
                    .and_then(|id| Uuid::parse_str(id).ok())
                    .context("Invalid approval ID")?;
                let choice = match (fields.next(), fields.next()) {
                    (Some("once"), None) => Decision::Once,
                    (Some("trust"), None) => Decision::Trust,
                    (Some("deny"), None) => Decision::Deny,
                    _ => bail!("Invalid owner decision"),
                };
                let pending = access
                    .approval
                    .as_mut()
                    .filter(|pending| pending.id == id)
                    .context("Approval is no longer pending")?;
                ensure!(
                    pending.can_trust || !matches!(choice, Decision::Trust),
                    "This request can only be approved once"
                );
                pending
                    .sender
                    .take()
                    .context("Approval is no longer pending")?
                    .send(choice)
                    .map_err(|_| anyhow::anyhow!("Client no longer waiting for approval"))?;
            }
            _ => bail!("Invalid device access command"),
        }
        Ok(json!({
            "enabled": true,
            "hasPassword": self.authority.has_password(),
            "hostFingerprint": self.authority.host_pin(),
            "remoteCode": derive_remote_code(&self.identity.id),
            "tempPassword": self.authority.temp_password().as_str(),
            "tempPasswordRotationMode": self.authority.temp_password_rotation_mode().as_str(),
            "tempPasswordRotationMinutes": self.authority.temp_password_rotation_minutes(),
            "trustedDevices": self.authority.trusted_devices(),
        }))
    }

    pub(super) fn invitation_command(&self, command: &str, payload: &str) -> Result<Value> {
        let mut access = self.access.lock().unwrap_or_else(|e| e.into_inner());
        let addresses = enrollment_transport::invitation_addresses(self.bind.ip());
        if !self.authority.invitation_active()
            || access
                .invitation
                .as_ref()
                .and_then(|invite| invite.address)
                .is_some_and(|address| !addresses.contains(&address))
        {
            self.authority.close_invitation();
            access.invitation = None;
            access.close_tunnel();
        }
        let secret = match command {
            "invite-list" if payload.is_empty() => None,
            "invite-create" => {
                ensure!(
                    self.authority.enabled(),
                    "Enable device access to create an invitation"
                );
                let host_id =
                    Uuid::parse_str(&self.identity.id).context("Invalid Host identity")?;
                ensure!(!host_id.is_nil(), "Invalid Host identity");
                let expires_at_unix_seconds = invitations_expiry()?;
                let (address, secret) = if payload == "p2p" {
                    ensure!(
                        self.authority.has_password(),
                        "未设置主机连接密码，无法开启公网 P2P 直连。"
                    );
                    ensure!(
                        self.bind.ip().is_unspecified() || self.bind == network::loopback_v4(),
                        "P2P invitations require the Host to listen on 127.0.0.1"
                    );
                    let listener = if access.tunnel_listener.is_none() {
                        let listener =
                            TcpListener::bind((Ipv4Addr::LOCALHOST, PRIVATE_COMPANION_PORT))
                                .context("P2P Host Companion listener")?;
                        listener.set_nonblocking(true)?;
                        Some(listener)
                    } else {
                        None
                    };
                    let secret = self.authority.mint_tunnel_invitation()?;
                    access.stop_file_tunnels();
                    if let Some(listener) = listener {
                        access.tunnel_listener = Some(listener);
                    }
                    access
                        .pending_display
                        .take_if(|lease| lease.route == ChannelRoute::Tunnel);
                    (None, secret)
                } else {
                    let address: Ipv4Addr =
                        payload.parse().context("Select a Host IPv4 address")?;
                    ensure!(
                        addresses.contains(&address),
                        "Selected address is unavailable on this Host"
                    );
                    let secret = self.authority.mint_invitation(IpAddr::V4(address))?;
                    access.close_tunnel();
                    (Some(address), secret)
                };
                access.invitation = Some(ActiveInvitation {
                    id: Uuid::new_v4(),
                    address,
                    expires_at_unix_seconds,
                });
                Some(Zeroizing::new(hex::encode_upper(secret.as_ref())))
            }
            "invite-renew" => {
                let expires_at_unix_seconds = invitations_expiry()?;
                let invite = active_invitation(&mut access, payload)?;
                ensure!(
                    invite.address.is_none() && self.authority.renew_tunnel_invitation(),
                    "P2P invitation is no longer active"
                );
                invite.expires_at_unix_seconds = expires_at_unix_seconds;
                None
            }
            "invite-revoke" => {
                active_invitation(&mut access, payload)?;
                self.authority.close_invitation();
                access.invitation = None;
                access.close_tunnel();
                None
            }
            _ => bail!("Invalid invitation command"),
        };
        let invitation = access.invitation.as_ref().map(|invite| {
            let mut response = json!({
                "id": invite.id.to_string(),
                "hostId": self.identity.id,
                "hostFingerprint": self.authority.host_pin(),
                "addresses": invite.address.iter().map(Ipv4Addr::to_string).collect::<Vec<_>>(),
                "mode": if invite.address.is_some() { "direct" } else { "p2p" },
                "httpPort": self.port,
                "expiresAtUnixSeconds": invite.expires_at_unix_seconds,
            });
            if let Some(secret) = &secret {
                response["secret"] = json!(secret.as_str());
            }
            response
        });
        let addresses: Vec<_> = addresses
            .into_iter()
            .map(|address| address.to_string())
            .collect();
        Ok(json!({"ok": true, "addresses": addresses, "invitation": invitation}))
    }

    pub(super) fn app_command(&self, command: &str, payload: &str) -> Result<Vec<Application>> {
        let _access = self.access.lock().unwrap_or_else(|e| e.into_inner());
        match command {
            "apps" if payload.is_empty() => self.catalog.list(),
            "publish-app" => self.catalog.publish(payload),
            "unpublish-app" => {
                let id = payload.parse::<i32>().context("Invalid application ID")?;
                ensure!(id > 0, "Invalid application ID");
                self.catalog.unpublish(id)
            }
            _ => bail!("Invalid application command"),
        }
    }

    pub(super) fn super_screen_isolate_enabled(&self) -> bool {
        self.sessions.super_screen_isolate_enabled()
    }

    pub(super) fn set_super_screen_isolate(&self, enabled: bool) -> Result<()> {
        identity::save(&self.super_screen_isolate_path, &json!(enabled))?;
        self.sessions.set_super_screen_isolate(enabled);
        println!("Super screen isolate: {enabled}");
        Ok(())
    }

    pub(super) fn super_screen_isolate_command<'a>(
        &self,
        mut arguments: impl Iterator<Item = &'a str>,
    ) -> Value {
        let _access = self.access.lock().unwrap_or_else(|e| e.into_inner());
        let result = match (arguments.next(), arguments.next()) {
            (None, None) => Ok(()),
            (Some(value), None) => value
                .parse::<bool>()
                .context("Invalid super screen isolate setting")
                .and_then(|enabled| self.set_super_screen_isolate(enabled)),
            _ => Err(anyhow::anyhow!("Invalid super screen isolate command")),
        };
        let enabled = self.super_screen_isolate_enabled();
        match result {
            Ok(()) => json!({"ok": true, "enabled": enabled}),
            Err(error) => json!({"ok": false, "error": error.to_string(), "enabled": enabled}),
        }
    }

    pub(super) fn session_command<'a>(
        &self,
        command: &str,
        mut arguments: impl Iterator<Item = &'a str>,
    ) -> Value {
        let _access = self.access.lock().unwrap_or_else(|e| e.into_inner());
        let result = match (command, arguments.next(), arguments.next()) {
            ("session", None, None) => Ok(()),
            ("session-guardian", Some(value), None) => value.parse::<bool>()
                .context("Invalid session guardian setting")
                .and_then(|enabled| {
                    identity::save(&self.guardian_path, &json!(enabled))?;
                    self.sessions.set_guardian(enabled);
                    Ok(())
                }),
            ("disconnect-session", Some(id), None) if valid_command_id(id) => Uuid::parse_str(id)
                .context("Invalid session ID")
                .and_then(|id| {
                    ensure!(self.sessions.disconnect(id), "Session is no longer active");
                    self.remote_scale_percent.store(0, Ordering::Release);
                    Ok(())
                }),
            ("release-session", Some(id), None) if valid_command_id(id) => Uuid::parse_str(id)
                .context("Invalid session ID")
                .and_then(|id| {
                    ensure!(self.sessions.release_retained(id), "retained_session_changed");
                    self.remote_scale_percent.store(0, Ordering::Release);
                    Ok(())
                }),
            _ => Err(anyhow::anyhow!("Invalid session command")),
        };
        let (session, retained) = self.sessions.overview();
        let retained = retained.map(|id| id.to_string());
        let guardian_enabled = self.sessions.guardian_enabled();
        match result {
            Ok(()) => {
                json!({"ok": true, "session": session, "retainedSessionId": retained, "guardianEnabled": guardian_enabled})
            }
            Err(error) => {
                json!({"ok": false, "error": error.to_string(), "session": session, "retainedSessionId": retained, "guardianEnabled": guardian_enabled})
            }
        }
    }

    pub(super) fn switch_display_command<'a>(
        self: &Arc<Self>,
        request: &str,
        mut arguments: impl Iterator<Item = &'a str>,
    ) {
        let session = arguments
            .next()
            .filter(|id| valid_command_id(id))
            .and_then(|id| Uuid::parse_str(id).ok());
        let target = arguments
            .next()
            .and_then(|display| display.parse::<u32>().ok())
            .filter(|display| *display != 0);
        let (Some(session), Some(target), None) = (session, target, arguments.next()) else {
            self.reply_display_switch(request, Err("invalid_request"));
            return;
        };
        if self.local_display_switch.swap(true, Ordering::AcqRel) {
            self.reply_display_switch(request, Err("display_switching"));
            return;
        }
        let host = self.clone();
        let id = request.to_owned();
        if thread::Builder::new()
            .name("piulink-display-switch".into())
            .spawn(move || {
                let ticket = {
                    let _access = host.access.lock().unwrap_or_else(|e| e.into_inner());
                    host.sessions.switch_local_display(session, target)
                };
                let result = match ticket {
                    Some(update) => update
                        .and_then(|ticket| ticket.wait())
                        .map(|display| (session, display.display))
                        .map_err(|error| error.code()),
                    None => Err("session_required"),
                };
                host.reply_display_switch(&id, result);
                host.local_display_switch.store(false, Ordering::Release);
            })
            .is_err()
        {
            self.local_display_switch.store(false, Ordering::Release);
            self.reply_display_switch(request, Err("output_unavailable"));
        }
    }

    pub(super) fn reply_display_switch(
        &self,
        request: &str,
        result: std::result::Result<(Uuid, u32), &'static str>,
    ) {
        let (session, retained) = self.sessions.overview();
        let retained = retained.map(|id| id.to_string());
        let result = result.and_then(|(id, display)| {
            let active = session
                .as_ref()
                .filter(|active| active.id == id.to_string())
                .ok_or("session_required")?;
            (active.display_id == Some(display))
                .then_some(())
                .ok_or("outputs_changed")
        });
        let reply = match result {
            Ok(()) => json!({"ok": true, "session": session, "retainedSessionId": retained}),
            Err(error) => {
                json!({"ok": false, "error": error, "session": session, "retainedSessionId": retained})
            }
        };
        println!("Session reply {request} {reply}");
    }

    pub(super) fn device_command<'a>(
        &self,
        command: &str,
        mut arguments: impl Iterator<Item = &'a str>,
    ) -> Result<Vec<Value>> {
        match (
            command,
            arguments.next(),
            arguments.next(),
            arguments.next(),
        ) {
            ("devices", None, None, None) => self.paired_devices(),
            ("unpair-all", None, None, None) => self.revoke_all_clients(),
            ("unpair", Some(id), None, None) if valid_command_id(id) => {
                self.change_client(paired_clients::Change::Remove(id))
            }
            ("device-enabled", Some(id), Some(enabled), None) if valid_command_id(id) => self
                .change_client(paired_clients::Change::Enable(
                    id,
                    enabled.parse().context("Invalid device enabled setting")?,
                )),
            _ => bail!("Invalid paired device command"),
        }
    }
}

pub(super) fn derive_remote_code(host_id: &str) -> String {
    let digest = Sha256::digest(
        format!(
            "piulink-remote-code-v1\n{}",
            host_id.trim().to_ascii_lowercase()
        )
        .as_bytes(),
    );
    let mut buf = [0u8; 8];
    buf.copy_from_slice(&digest[..8]);
    let val = u64::from_be_bytes(buf);
    format!("{:09}", 100_000_000u64 + (val % 900_000_000u64))
}

pub(super) fn active_invitation<'a>(
    access: &'a mut AccessState,
    value: &str,
) -> Result<&'a mut ActiveInvitation> {
    ensure!(valid_command_id(value), "Invalid invitation ID");
    let id = Uuid::parse_str(value)?;
    access
        .invitation
        .as_mut()
        .filter(|invite| invite.id == id)
        .context("Invitation is no longer active")
}

pub(super) fn invitations_expiry() -> Result<u64> {
    Ok((SystemTime::now() + INVITATION_LIFETIME)
        .duration_since(UNIX_EPOCH)?
        .as_secs())
}

pub(super) fn command_payload<'a>(line: &'a str, command: &str, request: &str) -> &'a str {
    // The command and request were taken from the first two whitespace tokens.
    line.trim_ascii_start()[command.len()..].trim_ascii_start()[request.len()..].trim_ascii()
}


pub(super) fn valid_command_id(value: &str) -> bool {
    value.len() == 36 && Uuid::parse_str(value).is_ok()
}

pub(super) fn input_access_result(
    request: bool,
    preflight: impl FnOnce() -> bool,
    prompt: impl FnOnce() -> bool,
) -> Value {
    let allowed = preflight() || (request && prompt());
    json!({"ok": true, "allowed": allowed})
}

pub(super) fn reply_input_access(request: &str, prompt: bool) {
    let reply = input_access_result(prompt, Input::has_access, Input::request_access);
    println!("Input access reply {request} {reply}");
}

pub(super) fn request_input_access(request: &str) {
    if INPUT_ACCESS_PROMPT.swap(true, Ordering::AcqRel) {
        reply_input_access(request, false);
        return;
    }
    let id = request.to_owned();
    if thread::Builder::new()
        .name("piulink-input-permission".into())
        .spawn(move || {
            struct PendingPrompt;
            impl Drop for PendingPrompt {
                fn drop(&mut self) {
                    INPUT_ACCESS_PROMPT.store(false, Ordering::Release);
                }
            }
            let _pending = PendingPrompt;
            reply_input_access(&id, true);
        })
        .is_err()
    {
        INPUT_ACCESS_PROMPT.store(false, Ordering::Release);
        println!(
            "Input access reply {request} {}",
            json!({"ok": false, "allowed": false, "error": "Could not request input access"})
        );
    }
}

