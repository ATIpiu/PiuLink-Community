use super::*;

pub(super) fn recover_bulk_unpair(profile: &Path, identity: &Identity, authority: &Authority) -> Result<()> {
    let metadata = match fs::symlink_metadata(profile.join(BULK_UNPAIR_MARKER)) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        metadata.is_file() && metadata.len() == 0 && metadata.mode() & 0o077 == 0,
        "Invalid device revocation marker"
    );
    finish_bulk_unpair(profile, identity, authority, None)
}

pub(super) fn finish_bulk_unpair(
    profile: &Path,
    identity: &Identity,
    authority: &Authority,
    live_peers: Option<&TransferPeers>,
) -> Result<()> {
    authority.revoke_all()?;
    if let Some(peers) = live_peers {
        peers.remove_all()?;
    } else {
        TransferPeers::open(profile)?.remove_all()?;
    }
    identity.change_clients(paired_clients::Change::Clear)?;

    // Keep the intent file until every state-file rename is durable.
    let directory = fs::File::open(profile)?;
    directory.sync_all()?;
    fs::remove_file(profile.join(BULK_UNPAIR_MARKER))?;
    directory.sync_all()?;
    Ok(())
}

impl Host {
    pub(super) fn find_paired_by_fingerprint(
        &self,
        state: &Value,
        fp: &str,
    ) -> Result<Option<(String, rustls::pki_types::CertificateDer<'static>)>> {
        let target = fp.trim().to_ascii_uppercase();
        if target.len() != 64 {
            return Ok(None);
        }
        let listing = paired_clients::list(state)?;
        let Some(rows) = listing["named_certs"].as_array() else {
            return Ok(None);
        };
        for row in rows {
            if let Some(uuid) = row["uuid"].as_str() {
                if let Some((name, cert)) = paired_clients::find_by_uuid(state, uuid)? {
                    if hex::encode_upper(Sha256::digest(cert.as_ref())) == target {
                        return Ok(Some((name, cert)));
                    }
                }
            }
        }
        Ok(None)
    }

    pub(super) fn paired_devices(&self) -> Result<Vec<Value>> {
        let state = self.identity.state()?;
        let listing = paired_clients::list(&state)?;
        let rows = listing["named_certs"]
            .as_array()
            .context("Invalid pairing list")?;
        Ok(rows
            .iter()
            .filter_map(|device| {
                let digest = device["uuid"]
                    .as_str()
                    .and_then(|uuid| paired_clients::find_by_uuid(&state, uuid).ok().flatten())
                    .map(|(_, cert)| {
                        let hash = Sha256::digest(cert.as_ref());
                        let mut bytes = [0u8; 32];
                        bytes.copy_from_slice(&hash);
                        bytes
                    });
                if digest
                    .as_ref()
                    .is_some_and(|owner| self.authority.is_once_owner(owner))
                {
                    return None;
                }
                let fp = digest.map(hex::encode_upper).unwrap_or_default();
                Some(json!({
                    "id": device["uuid"],
                    "name": device["name"],
                    "enabled": device["enabled"],
                    "fingerprint": fp,
                }))
            })
            .collect())
    }

    pub(super) fn revoke_all_clients(&self) -> Result<Vec<Value>> {
        let mut _stopping: Option<crate::session::StoppingSession> = None;
        let mut access = self.access.lock().unwrap();
        ensure!(self.authorization_open(), BULK_UNPAIR_PENDING);
        let profile = self.identity.profile();
        let intent = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(profile.join(BULK_UNPAIR_MARKER))
        {
            Ok(intent) => intent,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                self.revocation_pending.store(true, Ordering::Release);
                bail!(BULK_UNPAIR_PENDING);
            }
            Err(error) => {
                eprintln!("Could not start device revocation: {error}");
                bail!("bulk_revocation_unavailable");
            }
        };
        self.revocation_pending.store(true, Ordering::Release);
        access.pending_display = None;
        access.approval = None;
        access.invitation = None;
        access.close_tunnel();
        _stopping = self.sessions.detach_stop_clients(|_| true);
        if let Some(files) = &self.files {
            for job in files.jobs.lock().unwrap().values() {
                job.store(true, Ordering::Release);
            }
        }

        // The exclusive profile lock spans startup recovery and the Host lifetime.
        let result = (|| -> Result<()> {
            intent.sync_all()?;
            fs::File::open(profile)?.sync_all()?;
            finish_bulk_unpair(
                profile,
                &self.identity,
                &self.authority,
                self.files.as_ref().map(|files| &files.peers),
            )
        })();
        if let Err(error) = result {
            eprintln!("Device revocation requires recovery: {error}");
            bail!(BULK_UNPAIR_PENDING);
        }
        self.revocation_pending.store(false, Ordering::Release);
        drop(access);
        if let Some(stopping) = _stopping.take() {
            stopping.join();
        }
        Ok(Vec::new())
    }

    pub(super) fn change_client(&self, change: paired_clients::Change<'_>) -> Result<Vec<Value>> {
        // Hold the admission lock through the durable update and session detachment,
        // then drop it before joining the session worker thread.
        let mut _stopping: Option<crate::session::StoppingSession> = None;
        let mut access = self.access.lock().unwrap();
        let result = self.identity.change_clients_with(change, |revoked| {
            for certificate in revoked {
                let owner = certificate_owner(certificate.as_ref());
                self.authority.revoke(owner)?;
                if let Some(files) = &self.files {
                    files.peers.remove(certificate.as_ref())?;
                }
                if let Some(approval) = access
                    .approval
                    .as_mut()
                    .filter(|approval| approval.owner == owner)
                {
                    approval.sender.take();
                }
            }
            Ok(())
        })?;
        ensure!(result.found, "Device is no longer paired");
        for route in access.file_tunnels.values() {
            if result
                .revoked
                .iter()
                .any(|cert| certificate_owner(cert.as_ref()) == route.owner)
            {
                route.receiver.request_stop();
            }
        }
        access.pending_display.take_if(|lease| {
            result
                .revoked
                .iter()
                .any(|cert| certificate_owner(cert.as_ref()) == lease.owner)
        });
        _stopping = self
            .sessions
            .detach_stop_clients(|owner| result.revoked.iter().any(|cert| cert.as_ref() == owner));
        let devices = self.paired_devices()?;
        drop(access);
        if let Some(stopping) = _stopping.take() {
            stopping.join();
        }
        Ok(devices)
    }

    pub(super) fn serve_device_access(
        &self,
        socket: TcpStream,
        local: HostAddress,
        remote: HostAddress,
        protocol: Protocol,
        deadline: Instant,
    ) -> Result<()> {
        if !self.authorization_open() {
            return Ok(());
        }
        if self.access_connections.fetch_add(1, Ordering::Acquire) >= MAX_ACCESS_CLIENTS {
            self.access_connections.fetch_sub(1, Ordering::Release);
            return Ok(());
        }
        let _slot = AccessConnection(&self.access_connections);
        let mut stream = handshake(socket, self.enrollment_tls.clone(), deadline)?;
        let certificate = peer_certificate(&stream)?;
        let channel = observed_channel(&certificate, local, remote, protocol);
        let challenge = self
            .authority
            .begin(channel, protocol.is_companion());
        let response = write_frame(
            &mut stream,
            &ChallengeResponse {
                nonce: challenge.as_ref().map(|challenge| challenge.nonce.as_str()),
            },
        );
        if let Some(challenge) = challenge {
            let result = response.and_then(|()| {
                let proof = read_frame::<Proof>(&mut DeadlineReader {
                    stream: &mut stream,
                    deadline,
                })?;
                let outcome = self.authority.evaluate(&challenge, proof)?;
                let outcome = match outcome {
                    Outcome::Approval(approval) => {
                        self.wait_owner(&mut stream, channel, approval)?
                    }
                    outcome => outcome,
                };
                let reply = match outcome {
                    Outcome::Reply(reply) => reply,
                    Outcome::Enrollment(enrollment) => {
                        let mut access = self.access.lock().unwrap();
                        if let Some(approval) = access.approval.as_mut().filter(|pending| {
                            pending.owner == channel.owner
                                || !self.authority.approval_id_pending(pending.id)
                        }) {
                            approval.sender.take();
                        }
                        if !self.authorization_open() {
                            return write_frame(&mut stream, &Reply::new("Unavailable"));
                        }
                        self.authority
                            .enroll(enrollment, |name| {
                                self.identity
                                    .authorize_device_access(&certificate_pem(&certificate), name)
                            })
                            .unwrap_or_else(|error| {
                                eprintln!("Device access enrollment failed: {error}");
                                Reply::new("Unavailable")
                            })
                    }
                    Outcome::Approval(_) => Reply::new("Unavailable"),
                };
                write_frame(&mut stream, &reply)
            });
            self.authority.end(challenge.id);
            result?;
        } else {
            response?;
        }
        stream.conn.send_close_notify();
        stream.flush()?;
        Ok(())
    }

    pub(super) fn wait_owner(
        &self,
        stream: &mut StreamOwned<ServerConnection, TcpStream>,
        channel: Channel,
        approval: Approval,
    ) -> Result<Outcome> {
        stream
            .sock
            .set_read_timeout(Some(Duration::from_millis(100)))?;
        let id = approval.id;
        let receiver = {
            let mut access = self.access.lock().unwrap();
            if !self.authorization_open() || !self.authority.approval_pending(&approval) {
                return Ok(Outcome::Reply(Reply::new("Unavailable")));
            }
            if access.approval.is_some() {
                return Ok(Outcome::Reply(Reply::new("RateLimited")));
            }
            let (sender, receiver) = mpsc::sync_channel(1);
            access.approval = Some(PendingApproval {
                id,
                owner: channel.owner,
                sender: Some(sender),
                can_trust: approval.can_trust,
            });
            let event = json!({
                "id": id.to_string(),
                "name": approval.name,
                "address": network::address_text(channel.remote),
                "fingerprint": approval.can_trust.then_some(approval.fingerprint.as_str()),
                "canTrust": approval.can_trust,
            });
            println!("Device access approval {event}");
            receiver
        };
        let mut heartbeat = [0];
        let decision = loop {
            if self.stopped.load(Ordering::Acquire) {
                break Err("ApprovalInterrupted");
            }
            match receiver.try_recv() {
                Ok(decision) => break Ok(decision),
                Err(mpsc::TryRecvError::Disconnected) => break Err("ApprovalInterrupted"),
                Err(mpsc::TryRecvError::Empty) => (),
            }
            match stream.read(&mut heartbeat) {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    ()
                }
                _ => break Err("ApprovalInterrupted"),
            }
        };
        {
            let mut access = self.access.lock().unwrap();
            access.approval.take_if(|pending| pending.id == id);
            println!("Device access approval ended {id}");
        }
        match decision {
            Ok(decision) => self.authority.decide(approval, decision),
            Err(status) => Ok(Outcome::Reply(Reply::new(status))),
        }
    }

    pub(super) fn admitted(&self, certificate: &[u8]) -> Result<bool> {
        if !self.authorization_open() {
            return Ok(false);
        }
        self.identity
            .authorized_for_mode(certificate, self.authority.enabled())
    }

    pub(super) fn authorization_open(&self) -> bool {
        !self.stopped.load(Ordering::Acquire) && !self.revocation_pending.load(Ordering::Acquire)
    }

}
