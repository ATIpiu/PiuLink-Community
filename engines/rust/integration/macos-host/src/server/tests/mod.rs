use super::*;

mod companion_and_displays;
mod pairing_and_files;
mod session_and_config;

pub(super) fn fixture_host(identity: Identity, profile: &Path) -> Host {
    Host {
        authority: Authority::open(
            profile,
            &enrollment_transport::host_spki(&identity).unwrap(),
        )
        .unwrap(),
        enrollment_tls: enrollment_transport::tls(&identity).unwrap(),
        identity,
        catalog: Catalog::new(profile),
        access: Mutex::new(AccessState::default()),
        sessions: Sessions::new(PathBuf::new(), 47989, CodecSupport::AVC_ONLY, None),
        guardian_path: profile.join("session-guardian.json"),
        super_screen_isolate_path: profile.join("super-screen-isolate.json"),
        clipboard: None,
        microphone: Default::default(),
        microphone_auto: None,
        virtual_displays: Arc::new(Mutex::new(VirtualDisplays::new(Path::new(""), false))),
        files: Some({
            let files =
                FileTransfers::open(profile, transfer::PORT, profile.join("inbox")).unwrap();
            files.ready.store(true, Ordering::Release);
            files
        }),
        name: "Test host".into(),
        bind: network::loopback_v4(),
        port: LEGACY_GAMESTREAM_PORT,
        companion_port: COMPANION_PORT,
        connections: AtomicUsize::new(0),
        peers: PeerLimiter::new(MAX_CLIENTS_PER_PEER),
        access_connections: AtomicUsize::new(0),
        local_display_switch: AtomicBool::new(false),
        remote_scale_percent: AtomicU16::new(0),
        revocation_pending: AtomicBool::new(false),
        stopped: AtomicBool::new(false),
    }
}
