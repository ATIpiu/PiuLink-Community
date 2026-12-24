use super::*;

impl Host {
    pub(super) fn start_file_receiver(self: &Arc<Self>, files: &FileTransfers) -> Result<Receiver> {
        let tls_host = self.clone();
        let auth_host = self.clone();
        Receiver::start(
            self.bind.with_port(files.port),
            files.inbox.clone(),
            move || tls_host.identity.tls_for_mode(tls_host.authority.enabled()),
            move |certificate, id, token| {
                let _access = auth_host.access.lock().unwrap_or_else(|e| e.into_inner());
                auth_host.transfer_authorized(certificate)
                    && auth_host
                        .files
                        .as_ref()
                        .is_some_and(|files| files.peers.validate(certificate, id, token))
            },
        )
    }

    pub(super) fn reap_stopped_file_tunnels(&self) {
        let stopped: Vec<_> = {
            let mut access = self.access.lock().unwrap_or_else(|e| e.into_inner());
            let ids: Vec<_> = access
                .file_tunnels
                .iter()
                .filter(|(_, route)| route.receiver.stopping())
                .map(|(&id, _)| id)
                .collect();
            ids.into_iter()
                .filter_map(|id| access.file_tunnels.remove(&id))
                .collect()
        };
        drop(stopped);
    }

    pub(super) fn file_tunnel_command(
        self: &Arc<Self>,
        command: &str,
        payload: &str,
    ) -> std::result::Result<Option<u16>, &'static str> {
        self.reap_stopped_file_tunnels();
        if payload.len() > 512 {
            return Err("invalid_request");
        }
        let request: FileTunnelRequest =
            serde_json::from_str(payload).map_err(|_| "invalid_request")?;
        let mut owner = [0; 32];
        hex::decode_to_slice(&request.peer_fingerprint, &mut owner)
            .map_err(|_| "invalid_request")?;
        let parse_id = |value: &str| {
            valid_command_id(value)
                .then(|| Uuid::parse_str(value).ok())
                .flatten()
                .filter(|id| !id.is_nil())
                .ok_or("invalid_request")
        };
        let invite_id = parse_id(&request.invite_id)?;
        let route_id = parse_id(&request.route_id)?;
        let matches = |route: &FileTunnel| route.invite == invite_id && route.owner == owner;
        if command == "file-tunnel-remove" && request.port.is_none() {
            let removed = {
                let mut access = self.access.lock().unwrap_or_else(|e| e.into_inner());
                if access.file_tunnels.get(&route_id).is_some_and(matches) {
                    access.file_tunnels.remove(&route_id).map(|route| {
                        route.receiver.request_stop();
                        route
                    })
                } else {
                    None
                }
            };
            drop(removed);
            return Ok(None);
        }

        let files = self.ready_file_transfers().ok_or("transfer_unavailable")?;
        let mut access = self.access.lock().unwrap_or_else(|e| e.into_inner());
        if self.stopped.load(Ordering::Acquire)
            || !self.authority.tunnel_active()
            || !access
                .invitation
                .as_ref()
                .is_some_and(|invite| invite.id == invite_id && invite.address.is_none())
        {
            return Err("invitation_inactive");
        }
        match (command, request.port) {
            ("file-tunnel-open", None) => {
                if let Some(route) = access.file_tunnels.get(&route_id) {
                    return if matches(route) && !route.receiver.stopping() {
                        Ok(Some(route.receiver.local_addr().port()))
                    } else {
                        Err("route_conflict")
                    };
                }
                if access.file_tunnels.len() >= MAX_FILE_TUNNELS {
                    return Err("transfer_busy");
                }
                let receiver = self
                    .start_tunnel_file_receiver(files, route_id, invite_id, owner)
                    .map_err(|_| "transfer_unavailable")?;
                let port = receiver.local_addr().port();
                access.file_tunnels.insert(
                    route_id,
                    FileTunnel {
                        invite: invite_id,
                        owner,
                        receiver,
                        reverse_port: None,
                        directory_v1: AtomicBool::new(false),
                    },
                );
                Ok(Some(port))
            }
            ("file-tunnel-register", Some(port)) if port != 0 => {
                if port == files.port
                    || access.file_tunnels.iter().any(|(id, route)| {
                        route.receiver.local_addr().port() == port
                            || (*id != route_id && route.reverse_port == Some(port))
                    })
                {
                    return Err("route_conflict");
                }
                let route = access
                    .file_tunnels
                    .get_mut(&route_id)
                    .filter(|route| matches(route) && !route.receiver.stopping())
                    .ok_or("route_inactive")?;
                if route.reverse_port.is_some_and(|current| current != port) {
                    return Err("route_conflict");
                }
                route.reverse_port = Some(port);
                Ok(None)
            }
            _ => Err("invalid_request"),
        }
    }

    pub(super) fn start_tunnel_file_receiver(
        self: &Arc<Self>,
        files: &FileTransfers,
        route_id: Uuid,
        invite_id: Uuid,
        owner: [u8; 32],
    ) -> Result<Receiver> {
        let tls_host = Arc::downgrade(self);
        let auth_host = tls_host.clone();
        Receiver::start(
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            files.inbox.clone(),
            move || {
                let host = tls_host.upgrade().context("Host stopped")?;
                let (config, mut paired) = host.identity.tls_for_mode(true)?;
                paired.retain(|cert| certificate_owner(cert.as_ref()) == owner);
                ensure!(!paired.is_empty(), "Tunnel peer is no longer paired");
                Ok((config, paired))
            },
            move |certificate, id, token| {
                let Some(host) = auth_host.upgrade() else {
                    return false;
                };
                let access = host.access.lock().unwrap_or_else(|e| e.into_inner());
                certificate_owner(certificate) == owner
                    && host.authority.tunnel_active()
                    && access.file_tunnels.get(&route_id).is_some_and(|route| {
                        route.invite == invite_id
                            && route.owner == owner
                            && !route.receiver.stopping()
                            && access
                                .invitation
                                .as_ref()
                                .is_some_and(|invite| invite.id == invite_id)
                    })
                    && host.transfer_authorized(certificate)
                    && host
                        .files
                        .as_ref()
                        .is_some_and(|files| files.peers.validate(certificate, id, token))
            },
        )
    }

    pub(super) fn reap_file_tunnels(&self) {
        let routes = {
            let Ok(mut access) = self.access.try_lock() else {
                return;
            };
            access
                .file_tunnels
                .extract_if(|_, route| route.receiver.stopping())
                .map(|(_, route)| route)
                .collect::<Vec<_>>()
        };
        drop(routes);
    }

    pub(super) fn ready_file_transfers(&self) -> Option<&FileTransfers> {
        self.files
            .as_ref()
            .filter(|files| files.ready.load(Ordering::Acquire))
    }

    // Callers hold the admission lock to serialize checks with pairing revocation.
    pub(super) fn transfer_authorized(&self, certificate: &[u8]) -> bool {
        self.admitted(certificate).unwrap_or(false)
    }

    pub(super) fn file_command(self: &Arc<Self>, command: &str, request: Uuid, payload: &str) {
        match command {
            "file-peers" => {
                let reply = match self.ready_file_transfers().filter(|_| payload.is_empty()) {
                    Some(files) => {
                        let access = self.access.lock().unwrap_or_else(|e| e.into_inner());
                        let tunnel_active = self.authority.tunnel_active();
                        let peers: Vec<_> = files
                            .peers
                            .list()
                            .iter()
                            .filter_map(|(id, peer)| {
                                let certificate = peer.certificate().ok()?;
                                self.transfer_authorized(&certificate).then(|| {
                                    let (mut tunneled, mut tunnel_directory) = (false, false);
                                    if tunnel_active {
                                        for route in access
                                            .live_file_tunnels(certificate_owner(&certificate))
                                            .filter(|route| route.reverse_port.is_some())
                                        {
                                            tunneled = true;
                                            tunnel_directory |=
                                                route.directory_v1.load(Ordering::Acquire);
                                        }
                                    }
                                    serde_json::to_value(peer.summary(
                                        id.clone(),
                                        tunneled,
                                        tunnel_directory,
                                    ))
                                    .expect("Serializable file peer")
                                })
                            })
                            .collect();
                        json!({"ok": true, "peers": peers})
                    }
                    None => json!({"ok": false, "error": "transfer_unavailable"}),
                };
                println!("File peers reply {request} {reply}");
            }
            "file-send" => {
                if let Err(error) = self.start_file_send(request, payload) {
                    file_send_reply(request, Err(error));
                }
            }
            "file-send-cancel" if payload.is_empty() => {
                if let Some(files) = &self.files {
                    if let Some(job) = files.jobs.lock().unwrap_or_else(|e| e.into_inner()).get(&request) {
                        job.store(true, Ordering::Release);
                    }
                }
            }
            _ => (),
        }
    }

    pub(super) fn start_file_send(
        self: &Arc<Self>,
        request: Uuid,
        payload: &str,
    ) -> std::result::Result<(), &'static str> {
        let files = self.ready_file_transfers().ok_or("transfer_unavailable")?;
        let args: FileSendRequest = serde_json::from_str(payload).map_err(|_| "invalid_request")?;
        let mut fingerprint = [0; 32];
        hex::decode_to_slice(&args.peer_id, &mut fingerprint).map_err(|_| "invalid_request")?;
        if !args.path.is_absolute() {
            return Err("invalid_request");
        }
        let (peer, endpoints) = {
            let access = self.access.lock().unwrap_or_else(|e| e.into_inner());
            let peer = files
                .peers
                .get(&hex::encode(fingerprint))
                .ok_or("peer_unavailable")?;
            if !self.transfer_authorized(&peer.certificate().map_err(|_| "peer_unavailable")?) {
                return Err("peer_unavailable");
            }
            let mut endpoints = Vec::new();
            if self.authority.tunnel_active() {
                endpoints.extend(access.live_file_tunnels(fingerprint).filter_map(|route| {
                    if args.directory && !route.directory_v1.load(Ordering::Acquire) {
                        return None;
                    }
                    Some(SendEndpoint::tunnel(
                        route.reverse_port?,
                        route.receiver.stop_token(),
                    ))
                }));
            }
            if !args.directory || peer.directory_ready() {
                endpoints.extend(peer.lan_addresses().map(SendEndpoint::lan));
            }
            if endpoints.is_empty() {
                return Err(if args.directory {
                    "directory_unsupported"
                } else {
                    "peer_unreachable"
                });
            }
            (peer, endpoints)
        };
        let mut jobs = files.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if jobs.contains_key(&request) {
            return Ok(());
        }
        if jobs.len() >= MAX_FILE_SENDS {
            return Err("transfer_busy");
        }
        let canceled = Arc::new(AtomicBool::new(false));
        jobs.insert(request, canceled.clone());
        let host = self.clone();
        let worker = thread::Builder::new()
            .name("piulink-file-send".into())
            .spawn(move || {
                let Some(files) = host.files.as_ref() else {
                    file_send_reply(request, Err("transfer_unavailable"));
                    return;
                };
                let target = SendTarget {
                    endpoints: &endpoints,
                    fingerprint,
                    device_id: &peer.device_id,
                    token: &peer.token,
                };
                let authorize = |cert: &[u8]| {
                    let _access = host.access.lock().unwrap_or_else(|e| e.into_inner());
                    host.transfer_authorized(cert)
                        && files.peers.validate(cert, &peer.device_id, &peer.token)
                };
                let progress = |sent, total| {
                    println!(
                        "File send progress {request} {}",
                        json!({"sent": sent, "total": total})
                    )
                };
                let result = if args.directory {
                    transfer::send_directory(
                        &args.path,
                        target,
                        &files.identity,
                        authorize,
                        &canceled,
                        progress,
                    )
                } else {
                    transfer::send_file(
                        &args.path,
                        target,
                        &files.identity,
                        authorize,
                        &canceled,
                        progress,
                    )
                };
                files.jobs.lock().unwrap_or_else(|e| e.into_inner()).remove(&request);
                let result = result.map_err(|error| {
                    if canceled.load(Ordering::Acquire) {
                        "cancelled"
                    } else if error.is::<transfer::FolderPreparationFailed>() {
                        "folder_prepare_failed"
                    } else {
                        "transfer_failed"
                    }
                });
                file_send_reply(request, result);
            });
        if worker.is_err() {
            jobs.remove(&request);
            return Err("transfer_unavailable");
        }
        Ok(())
    }
}

pub(super) fn file_send_reply(request: Uuid, result: std::result::Result<(), &'static str>) {
    let reply = match result {
        Ok(()) => json!({"ok": true}),
        Err(error) => json!({"ok": false, "error": error}),
    };
    println!("File send reply {request} {reply}");
}

