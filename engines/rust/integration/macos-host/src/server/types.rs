use super::*;

pub(super) struct DiagnosticsReadiness {
    pub(super) host_id: Option<Uuid>,
    pub(super) http: u16,
    pub(super) https: u16,
    pub(super) companion: u16,
    pub(super) file_transfer: Option<u16>,
    // The DNS-SD registration handle lives on the listener thread for this
    // process lifetime. This value records registration acceptance only.
    pub(super) discovery: bool,
}

pub(super) struct RemoteMicrophone {
    pub(super) helper: PathBuf,
    pub(super) uid: String,
    pub(super) name: String,
    pub(super) default_input_route: Option<PathBuf>,
    pub(super) claimed: AtomicBool,
    pub(super) active: AtomicBool,
    pub(super) use_probe: Mutex<Option<(Instant, Option<bool>)>>,
}

impl RemoteMicrophone {
    pub(super) fn claim(&self) -> Option<MicrophoneConnection<'_>> {
        (!self.claimed.swap(true, Ordering::AcqRel)).then(|| MicrophoneConnection(self))
    }

    pub(super) fn supported_use(&self) -> Option<bool> {
        let mut cached = self.use_probe.lock().unwrap();
        if let Some((time, active)) = *cached {
            if time.elapsed() < MICROPHONE_USE_TTL {
                return active;
            }
        }
        let active = microphone::in_use(&self.helper, &self.uid).ok();
        *cached = Some((Instant::now(), active));
        active
    }
}

pub(super) struct MicrophoneConnection<'a>(&'a RemoteMicrophone);

impl Drop for MicrophoneConnection<'_> {
    fn drop(&mut self) {
        self.0.active.store(false, Ordering::Release);
        self.0.claimed.store(false, Ordering::Release);
    }
}

pub(super) struct FileTransfers {
    pub(super) identity: TransferIdentity,
    pub(super) peers: TransferPeers,
    pub(super) port: u16,
    pub(super) inbox: PathBuf,
    pub(super) ready: AtomicBool,
    pub(super) jobs: Mutex<HashMap<Uuid, Arc<AtomicBool>>>,
}

impl FileTransfers {
    pub(super) fn open(profile: &Path, port: u16, inbox: PathBuf) -> Result<Self> {
        let sweep_inbox = inbox.clone();
        let _ = thread::Builder::new()
            .name("piulink-sweep-inbox".into())
            .spawn(move || transfer::sweep_stale_temps(&sweep_inbox));
        Ok(Self {
            identity: TransferIdentity::load(profile)?,
            peers: TransferPeers::open(profile)?,
            port,
            inbox,
            ready: AtomicBool::new(false),
            jobs: Mutex::new(HashMap::new()),
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct FileSendRequest {
    pub(super) peer_id: String,
    pub(super) path: PathBuf,
    #[serde(default, deserialize_with = "crate::displays::deserialize_null_default")]
    pub(super) directory: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct FileTunnelRequest {
    pub(super) invite_id: String,
    pub(super) peer_fingerprint: String,
    pub(super) route_id: String,
    pub(super) port: Option<u16>,
}

pub(super) struct FileTunnel {
    pub(super) invite: Uuid,
    pub(super) owner: [u8; 32],
    pub(super) receiver: Receiver,
    pub(super) reverse_port: Option<u16>,
    pub(super) directory_v1: AtomicBool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct InputStatusRequest {
    pub(super) session_id: String,
    pub(super) action: InputStatusAction,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum InputStatusAction {
    TextFocus,
    ViewportPointer,
    ViewportCaret,
    VirtualMicrophoneUse,
}

impl InputStatusRequest {
    pub(super) fn parse(body: &[u8]) -> Option<(Uuid, InputStatusAction)> {
        let request: Self = serde_json::from_slice(body).ok()?;
        if !valid_command_id(&request.session_id) {
            return None;
        }
        Some((Uuid::parse_str(&request.session_id).ok()?, request.action))
    }
}

impl InputStatusAction {
    pub(super) fn probe(self, display: u32) -> Option<Value> {
        match self {
            Self::TextFocus => {
                Input::text_focus_at_pointer(display).map(|active| json!({"active": active}))
            }
            Self::ViewportPointer | Self::ViewportCaret => {
                let (pointer, caret) =
                    Input::viewport(display, matches!(self, Self::ViewportCaret))?;
                let position = |(x, y)| json!({"x": x, "y": y});
                Some(json!({"pointer": pointer.map(position), "caret": caret.map(position)}))
            }
            Self::VirtualMicrophoneUse => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Protocol {
    Http,
    GameStreamTls,
    Companion,
    TunnelCompanion,
}

impl Protocol {
    pub(super) fn is_companion(self) -> bool {
        matches!(self, Self::Companion | Self::TunnelCompanion)
    }
}

#[derive(Default)]
pub(super) struct AccessState {
    pub(super) pending_display: Option<DisplayLease>,
    pub(super) approval: Option<PendingApproval>,
    pub(super) invitation: Option<ActiveInvitation>,
    pub(super) tunnel_listener: Option<TcpListener>,
    pub(super) file_tunnels: HashMap<Uuid, FileTunnel>,
}

pub(super) struct ActiveInvitation {
    pub(super) id: Uuid,
    pub(super) address: Option<Ipv4Addr>,
    pub(super) expires_at_unix_seconds: u64,
}

pub(super) struct PendingApproval {
    pub(super) id: Uuid,
    pub(super) owner: [u8; 32],
    pub(super) can_trust: bool,
    pub(super) sender: Option<mpsc::SyncSender<Decision>>,
}

pub(super) struct DisplayLease {
    pub(super) request: Uuid,
    pub(super) owner: [u8; 32],
    pub(super) address: HostAddress,
    pub(super) local: HostAddress,
    pub(super) route: ChannelRoute,
    pub(super) display: u32,
    pub(super) expires: Instant,
}

impl DisplayLease {
    pub(super) fn same_peer(&self, owner: [u8; 32], remote: HostAddress, local: HostAddress) -> bool {
        self.owner == owner && self.address == remote && self.local == local
    }

    pub(super) fn matches_channel(&self, channel: Channel) -> bool {
        if self.route != channel.route {
            return false;
        }
        if self.route == ChannelRoute::Tunnel {
            return self.owner == channel.owner
                && self.address.ip().is_loopback()
                && self.local.ip().is_loopback()
                && channel.remote.ip().is_loopback()
                && channel.local.ip().is_loopback();
        }
        self.same_peer(channel.owner, channel.remote, channel.local)
    }
}

impl AccessState {
    pub(super) fn expire(&mut self) {
        self.pending_display
            .take_if(|lease| lease.expires <= Instant::now());
    }

    pub(super) fn can_prepare(&mut self, request: Uuid, channel: Channel, display: u32) -> bool {
        self.expire();
        self.pending_display.as_ref().is_none_or(|lease| {
            lease.owner == channel.owner
                || (lease.request == request
                    && lease.display == display
                    && lease.matches_channel(channel))
        })
    }

    pub(super) fn prepare(&mut self, request: Uuid, channel: Channel, display: u32) {
        self.expire();
        if self.pending_display.as_ref().is_some_and(|lease| {
            lease.request == request && lease.display == display && lease.matches_channel(channel)
        }) {
            return;
        }
        self.pending_display = Some(DisplayLease {
            request,
            owner: channel.owner,
            address: channel.remote,
            local: channel.local,
            route: channel.route,
            display,
            expires: Instant::now() + DISPLAY_LEASE_LIFETIME,
        });
    }

    pub(super) fn is_tunnel_launch(&self, request: Option<&str>, channel: Channel) -> bool {
        let Some(request) = request.and_then(|value| Uuid::parse_str(value).ok()) else {
            return false;
        };
        self.pending_display.as_ref().is_some_and(|lease| {
            lease.route == ChannelRoute::Tunnel
                && lease.request == request
                && lease.owner == channel.owner
                && lease.address.ip().is_loopback()
                && lease.local.ip().is_loopback()
                && channel.remote.ip().is_loopback()
                && channel.local.ip().is_loopback()
        })
    }

    pub(super) fn close_tunnel(&mut self) {
        self.tunnel_listener.take();
        self.stop_file_tunnels();
        self.pending_display
            .take_if(|lease| lease.route == ChannelRoute::Tunnel);
    }

    pub(super) fn stop_file_tunnels(&self) {
        for route in self.file_tunnels.values() {
            route.receiver.request_stop();
        }
    }

    pub(super) fn live_file_tunnels(&self, owner: [u8; 32]) -> impl Iterator<Item = &FileTunnel> {
        let invite = self
            .invitation
            .as_ref()
            .filter(|invite| invite.address.is_none());
        self.file_tunnels.values().filter(move |route| {
            route.owner == owner
                && invite.is_some_and(|invite| invite.id == route.invite)
                && !route.receiver.stopping()
        })
    }

    pub(super) fn consume(&mut self, request: Uuid, channel: Channel) -> Option<Preparation> {
        self.expire();
        self.pending_display
            .take_if(|lease| lease.request == request && lease.matches_channel(channel))
            .map(|lease| Preparation {
                request: lease.request,
                channel,
                display: lease.display,
            })
    }

    pub(super) fn launch_display(
        &mut self,
        request: Option<&str>,
        channel: Channel,
        required: bool,
    ) -> Option<Option<Preparation>> {
        if let Some(value) = request.filter(|value| !value.is_empty()) {
            let id = Uuid::parse_str(value).ok()?;
            return self.consume(id, channel).map(Some);
        }
        if required {
            return None;
        }
        // A receiver that ignores an explicitly prepared screen must never
        // start capturing the owner's default screen by omitting the lease ID.
        self.expire();
        let pending_for_peer = self
            .pending_display
            .as_ref()
            .is_some_and(|lease| lease.owner == channel.owner && lease.address == channel.remote);
        (!pending_for_peer).then_some(None)
    }

    pub(super) fn abort(&mut self, request: Uuid, channel: Channel) -> bool {
        self.expire();
        if self
            .pending_display
            .as_ref()
            .is_none_or(|lease| lease.request == request && lease.matches_channel(channel))
        {
            self.pending_display = None;
            true
        } else {
            false
        }
    }
}

pub(super) fn certificate_owner(certificate: &[u8]) -> [u8; 32] {
    Sha256::digest(certificate).into()
}

pub(super) fn observed_channel(
    certificate: &[u8],
    local: HostAddress,
    remote: HostAddress,
    protocol: Protocol,
) -> Channel {
    let route = if protocol == Protocol::TunnelCompanion {
        if local.ip().is_loopback() && remote.ip().is_loopback() {
            ChannelRoute::Tunnel
        } else {
            ChannelRoute::Unavailable
        }
    } else if enrollment_transport::local_route(local, remote) {
        ChannelRoute::Lan
    } else {
        ChannelRoute::Unavailable
    };
    Channel {
        owner: certificate_owner(certificate),
        local,
        remote,
        route,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DeviceAccessSettings {
    #[serde(default = "default_device_access_enabled")]
    pub(super) enabled: bool,
    pub(super) password: Option<String>,
}

pub(super) fn default_device_access_enabled() -> bool {
    true
}

pub(super) struct AccessConnection<'a>(pub(super) &'a AtomicUsize);

impl Drop for AccessConnection<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}
