use super::*;

#[test]
fn decoder_start_requires_parameter_sets_and_a_random_access_picture() {
    let avc = [0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 1, 0x65, 3];
    let hevc = [
        0, 0, 0, 1, 0x40, 1, 0, 0, 1, 0x42, 1, 0, 0, 1, 0x44, 1, 0, 0, 1, 0x26, 1,
    ];
    assert!(decoder_start(Codec::Avc, &avc));
    assert!(decoder_start(Codec::Hevc, &hevc));
    assert!(!decoder_start(Codec::Hevc, &hevc[..16]));
    assert!(!decoder_start(Codec::Avc, &avc[..11]));
    assert!(!decoder_start(Codec::Avc, &hevc));
}

#[test]
fn staged_capture_subprocesses_rollback_and_share_one_udp_and_rtp_stream() {
    use aes_gcm::{
        aead::{AeadInPlace, KeyInit},
        Aes128Gcm, Nonce, Tag,
    };
    use std::{fmt::Write as _, fs, net::UdpSocket, os::unix::fs::PermissionsExt};

    fn access_unit(marker: u8) -> Vec<u8> {
        let mut frame = Vec::new();
        for header in [0x67, 0x68, 0x65] {
            frame.extend([0, 0, 0, 1, header, marker]);
        }
        frame.resize(1518, marker);
        frame
    }

    fn print_frame(frame: &[u8]) -> String {
        let mut command = String::from("printf '");
        for byte in (frame.len() as u32).to_be_bytes().iter().chain(frame) {
            write!(command, "\\{byte:03o}").unwrap();
        }
        command.push('\'');
        command
    }

    let fixture = tempfile::tempdir().unwrap();
    let helper = fixture.path().join("capture-fixture");
    let old_frame = access_unit(b'A');
    let new_frame = access_unit(b'B');
    let commands = format!(
        "#!/bin/sh\nwhile [ \"$#\" -gt 0 ]; do\ncase \"$1\" in\n--display-id) display=\"$2\"; shift;;\n--request-access) prompt=1;;\nesac\nshift\ndone\ncase \"$display\" in\n10) frame=old;;\n20) [ -z \"$prompt\" ] || exit 1; frame=new;;\n*) exit 1;;\nesac\nfor f in 1 2 3; do\ncase \"$frame\" in\nold) {};;\nnew) {};;\nesac\ndone\nexec /bin/sleep 5\n",
        print_frame(&old_frame), print_frame(&new_frame),
    );
    fs::write(&helper, commands).unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();

    let mode = Mode::parse("1280x720x30").unwrap();
    let mut incumbent = CaptureWorker::start(&helper, mode, Codec::Avc, 4_500, 10, true).unwrap();
    let old_pid = incumbent.child.id();
    let receive_frame = |worker: &CaptureWorker| {
        worker
            .frames
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap()
    };
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let address = receiver.local_addr().unwrap();
    let stop = AtomicBool::new(false);
    let key = [3; 16];
    let aes = Aes128Gcm::new_from_slice(&key).unwrap();
    let mut packets = Packetizer::new(&key, 1024, 0, 0).unwrap();
    let send_and_check =
        |packetizer: &mut Packetizer, frame: &[u8], timestamp, sequence, index| {
            let shards = packetizer.packetize(frame, timestamp).unwrap();
            assert_eq!(shards.len(), 2);
            assert!(send_video(&shards, &stop, true, |packet| sender
                .send_to(packet, address))
            .unwrap());
            for i in 0..shards.len() {
                let mut packet = [0; 2048];
                let (length, source) = receiver.recv_from(&mut packet).unwrap();
                assert_eq!(source, sender.local_addr().unwrap());
                let (header, body) = packet[..length].split_at_mut(32);
                assert_eq!(
                    u64::from_le_bytes(header[..8].try_into().unwrap()),
                    sequence + i as u64
                );
                assert_eq!(
                    u32::from_le_bytes(header[12..16].try_into().unwrap()),
                    index
                );
                aes.decrypt_in_place_detached(
                    Nonce::from_slice(&header[..12]),
                    b"",
                    body,
                    Tag::from_slice(&header[16..]),
                )
                .unwrap();
                assert_eq!(
                    u16::from_be_bytes(body[2..4].try_into().unwrap()),
                    (sequence as usize + i) as u16
                );
                assert_eq!(
                    u32::from_be_bytes(body[4..8].try_into().unwrap()),
                    timestamp
                );
                if i == 0 {
                    assert_eq!(&body[40..58], &frame[..18]);
                }
            }
        };
    let reserve = || {
        let (reply, response) = mpsc::sync_channel(1);
        let busy = Arc::new(AtomicBool::new(true));
        (
            SwitchRequest {
                target: mode.session_display(20),
                desktop: None,
                in_place: false,
                deadline: Instant::now() + Duration::from_secs(1),
                reply,
                reservation: SwitchReservation(busy.clone()),
            },
            response,
            busy,
        )
    };
    let await_ready = |candidate: &CaptureSwitch| loop {
        if let Some(result) = candidate.poll(Codec::Avc) {
            break result.unwrap();
        }
        thread::sleep(Duration::from_millis(1));
    };

    let first = receive_frame(&incumbent);
    assert_eq!(first, old_frame);
    send_and_check(&mut packets, &first, 9000, 0, 1);

    let (request, reply, busy) = reserve();
    let candidate = CaptureSwitch::start(&helper, Codec::Avc, 4_500, true, request).unwrap();
    let replacement = await_ready(&candidate);
    assert_eq!(replacement, new_frame);
    let shards = packets.packetize(&replacement, 12000).unwrap();
    let mut calls = 0;
    assert!(!send_video(&shards, &stop, true, |packet| {
        calls += 1;
        if calls == 1 {
            Ok(packet.len())
        } else {
            Err(io::ErrorKind::WouldBlock.into())
        }
    })
    .unwrap());
    let mut retry_calls = 0;
    let mut delivered = 0;
    assert!(send_video(&shards, &stop, false, |packet| {
        retry_calls += 1;
        if retry_calls <= 2 {
            Err(io::ErrorKind::WouldBlock.into())
        } else {
            delivered += 1;
            Ok(packet.len())
        }
    })
    .unwrap());
    assert_eq!(delivered, shards.len());
    candidate.finish(&mut incumbent, Err(DisplaySwitchError::OutputUnavailable));
    assert_eq!(
        reply.recv().unwrap(),
        Err(DisplaySwitchError::OutputUnavailable)
    );
    assert!(!busy.load(Ordering::Acquire));
    assert_eq!(incumbent.child.id(), old_pid);
    let retained = receive_frame(&incumbent);
    assert_eq!(retained, old_frame);
    send_and_check(&mut packets, &retained, 15000, 4, 3);

    let (request, reply, busy) = reserve();
    let candidate = CaptureSwitch::start(&helper, Codec::Avc, 4_500, true, request).unwrap();
    let replacement = await_ready(&candidate);
    send_and_check(&mut packets, &replacement, 18000, 6, 4);
    candidate.finish(&mut incumbent, Ok(()));
    assert_eq!(reply.recv().unwrap(), Ok(mode.session_display(20)));
    assert!(!busy.load(Ordering::Acquire));
    assert_ne!(incumbent.child.id(), old_pid);
    let next = receive_frame(&incumbent);
    assert_eq!(next, new_frame);
    send_and_check(&mut packets, &next, 21000, 8, 5);
}

#[test]
fn inactive_selected_display_rejects_launch_before_opening_session() {
    let sessions = Sessions::new(
        PathBuf::new(),
        47989,
        CodecSupport::AVC_ONLY,
        Some(u32::MAX),
    );
    let local = "127.0.0.1:47989".parse::<SocketAddr>().unwrap();
    let result = sessions.launch(
        b"paired",
        local.into(),
        local.into(),
        Query::from([("mode".into(), "1920x1080x60".into())]),
        LaunchApplication::Open(Application::desktop()),
        None,
    );
    assert_eq!(
        result.unwrap_err().to_string(),
        "Selected display is unavailable"
    );
    assert!(!sessions.busy());
}

#[test]
fn negotiation_accepts_only_probed_codecs_and_dynamic_range() {
    let mode = Mode::parse("1280x720x30").unwrap();
    let offer = concat!(
        "a=x-nv-audio.surround.numChannels:2\n",
        "a=x-nv-audio.surround.channelMask:3\n",
        "a=x-nv-audio.surround.AudioQuality:0\n",
        "a=x-nv-general.useReliableUdp:13\n",
        "a=x-nv-video[0].packetSize:1024\n",
        "a=x-ss-general.encryptionEnabled:7\n",
        "a=x-nv-video[0].clientViewportWd:1280\n",
        "a=x-nv-video[0].clientViewportHt:720\n",
        "a=x-nv-video[0].maxFPS:30\n",
        "a=x-nv-vqos[0].bw.maximumBitrateKbps:10000\n",
        "a=x-nv-video[0].videoEncoderSlicesPerFrame:1\n",
        "a=x-nv-video[0].maxNumReferenceFrames:1\n",
    );
    let hevc_offer = format!("{offer}a=x-nv-vqos[0].bitStreamFormat:1\n");
    let hevc = CodecSupport {
        hevc: 2,
        ..CodecSupport::AVC_ONLY
    };
    let avc = mode.negotiate(offer, hevc).unwrap();
    assert_eq!(avc.codec, Codec::Avc);
    assert_eq!(avc.bitrate_kbps, 10_000);
    let configured = format!("{offer}a=x-ml-video.configuredBitrateKbps:20000\n");
    assert_eq!(mode.negotiate(&configured, hevc).unwrap().bitrate_kbps, 15_308);
    let excessive = format!("{offer}a=x-ml-video.configuredBitrateKbps:200000\n");
    assert_eq!(mode.negotiate(&excessive, hevc).unwrap().bitrate_kbps, 70_000);
    let too_low = offer.replace("maximumBitrateKbps:10000", "maximumBitrateKbps:99");
    assert_eq!(mode.negotiate(&too_low, hevc).err(), Some(461));
    assert_eq!(
        mode.negotiate(&hevc_offer, CodecSupport::AVC_ONLY).err(),
        Some(461)
    );
    assert_eq!(
        mode.negotiate(&hevc_offer, hevc).unwrap().codec,
        Codec::Hevc
    );
    let hdr_offer = format!("{hevc_offer}a=x-nv-video[0].dynamicRangeMode:1\n");
    assert_eq!(mode.negotiate(&hdr_offer, hevc).err(), Some(461));
    let main10 = CodecSupport { hevc: 3, ..hevc };
    assert_eq!(
        mode.negotiate(&hdr_offer, main10).unwrap().codec,
        Codec::HevcMain10
    );
    assert_eq!(
        mode.negotiate(&hevc_offer, main10).unwrap().codec,
        Codec::Hevc
    );
    let avc_hdr = format!("{offer}a=x-nv-video[0].dynamicRangeMode:1\n");
    assert_eq!(mode.negotiate(&avc_hdr, main10).err(), Some(461));
    let chroma = "a=x-ss-video[0].chromaSamplingType:1\n";
    let sdr_full = format!("{hevc_offer}{chroma}");
    let hdr_full = format!("{hdr_offer}{chroma}");
    let sdr_full_support = CodecSupport {
        yuv444: [false, true, false],
        ..main10
    };
    assert_eq!(mode.negotiate(&sdr_full, main10).err(), Some(461));
    assert_eq!(
        mode.negotiate(&sdr_full, sdr_full_support).unwrap().codec,
        Codec::Hevc444
    );
    assert_eq!(mode.negotiate(&hdr_full, sdr_full_support).err(), Some(461));
    let hdr_full_support = CodecSupport {
        yuv444_10: [false, true, false],
        ..sdr_full_support
    };
    assert_eq!(
        mode.negotiate(&hdr_full, hdr_full_support).unwrap().codec,
        Codec::Hevc444Main10
    );
    let av1_offer = format!("{offer}a=x-nv-vqos[0].bitStreamFormat:2\n");
    assert_eq!(mode.negotiate(&av1_offer, hevc).err(), Some(461));
    let av1_support = CodecSupport { av1: 2, ..hevc };
    assert_eq!(
        mode.negotiate(&av1_offer, av1_support).unwrap().codec,
        Codec::Av1
    );
    let fast_mode = Mode { fps: 144, ..mode };
    let fast_offer = av1_offer.replace(&format!("maxFPS:{}", mode.fps), "maxFPS:144");
    assert_ne!(fast_offer, av1_offer);
    assert_eq!(fast_mode.negotiate(&fast_offer, av1_support).err(), Some(461));
    for option in ["a=x-nv-video[0].dynamicRangeMode:1\n", chroma] {
        assert_eq!(
            mode.negotiate(&format!("{av1_offer}{option}"), av1_support)
                .err(),
            Some(461)
        );
    }
    let unencrypted = av1_offer.replace("encryptionEnabled:7", "encryptionEnabled:1");
    assert_ne!(unencrypted, av1_offer);
    assert_eq!(mode.negotiate(&unencrypted, av1_support).err(), Some(403));
}

#[test]
fn session_guardian_preserves_the_grace_period_for_each_retained_session() {
    let sessions = Sessions::new(PathBuf::new(), 47989, CodecSupport::AVC_ONLY, None);
    let owner = b"device certificate";
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let start = Instant::now();
    sessions.registry.lock().unwrap().last_launch = Some(test_launch(first, owner));
    assert_eq!(sessions.poll_guardian(start), None);
    sessions.set_guardian(true);
    assert_eq!(sessions.poll_guardian(start), None);
    assert_eq!(
        sessions.poll_guardian(start + Duration::from_secs(11)),
        None
    );
    assert_eq!(sessions.resume_application(owner), Some(DESKTOP));

    let (active, drained) = test_active(second, owner);
    let stop = active.stop.clone();
    {
        let mut registry = sessions.registry.lock().unwrap();
        registry.active = Some(active);
        registry.last_launch = Some(test_launch(second, owner));
    }
    let later = start + RETAINED_SESSION_GRACE;
    assert_eq!(sessions.poll_guardian(later), None);
    assert!(!stop.load(Ordering::Acquire));
    stop.store(true, Ordering::Release);
    assert_eq!(drained.recv_timeout(Duration::from_secs(1)), Ok(()));
    let deadline = Instant::now() + Duration::from_secs(1);
    while sessions.overview().0.is_some() {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    assert_eq!(sessions.poll_guardian(later), None);
    sessions.set_guardian(false);
    assert_eq!(sessions.poll_guardian(later + RETAINED_SESSION_GRACE), None);
    assert_eq!(sessions.overview().1, Some(second));
    sessions.set_guardian(true);
    assert_eq!(sessions.poll_guardian(later), None);
    assert_eq!(
        sessions.poll_guardian(later + RETAINED_SESSION_GRACE),
        Some(second)
    );
    assert_eq!(sessions.resume_application(owner), None);
}

#[test]
fn retained_session_can_only_be_released_without_an_active_session_and_by_exact_id() {
    let sessions = Sessions::new(PathBuf::new(), 47989, CodecSupport::AVC_ONLY, None);
    let owner = b"device certificate";
    let old_id = Uuid::new_v4();
    let new_id = Uuid::new_v4();
    let (active, drained) = test_active(new_id, owner);
    let stop = active.stop.clone();
    let launch = test_launch(old_id, owner);
    launch.resumable.store(false, Ordering::Release);
    let resumable = launch.resumable.clone();
    {
        let mut registry = sessions.registry.lock().unwrap();
        registry.last_launch = Some(launch);
    }
    assert_eq!(sessions.overview().1, None);
    assert!(!sessions.release_retained(old_id));
    resumable.store(true, Ordering::Release);
    assert_eq!(sessions.overview().1, Some(old_id));
    assert_eq!(sessions.resume_application(owner), Some(DESKTOP));

    {
        let mut registry = sessions.registry.lock().unwrap();
        registry.last_launch = Some(test_launch(new_id, owner));
        registry.active = Some(active);
    }
    assert!(sessions.overview().0.is_some());
    assert_eq!(sessions.overview().1, None);
    assert!(!sessions.release_retained(old_id));
    assert!(!sessions.release_retained(new_id));
    assert!(!stop.load(Ordering::Acquire));

    stop.store(true, Ordering::Release);
    assert_eq!(drained.recv_timeout(Duration::from_secs(1)), Ok(()));
    let deadline = Instant::now() + Duration::from_secs(1);
    while sessions.overview().0.is_some() {
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    assert_eq!(sessions.overview().1, Some(new_id));
    assert!(!sessions.release_retained(old_id));
    assert!(sessions.release_retained(new_id));
    assert_eq!(sessions.overview().1, None);
    assert_eq!(sessions.resume_application(owner), None);
    assert!(!sessions.release_retained(new_id));
}

#[test]
fn disconnect_rejects_stale_ids_and_drains_the_matching_session() {
    let sessions = Sessions::new(PathBuf::new(), 47989, CodecSupport::AVC_ONLY, None);
    assert!(sessions.overview().0.is_none());
    let owner = b"device certificate";
    let id = Uuid::new_v4();
    let (active, drained) = test_active(id, owner);
    let capture_state = active.capture_state.clone();
    {
        let mut registry = sessions.registry.lock().unwrap();
        registry.last_launch = Some(test_launch(id, owner));
        registry.active = Some(active);
    }

    assert_eq!(
        serde_json::to_value(sessions.overview().0).unwrap(),
        serde_json::json!({
            "id": id.to_string(), "address": "127.0.0.1",
            "width": 1280, "height": 720, "fps": 30, "displayId": null, "phase": "starting",
        })
    );
    assert!(!sessions.disconnect(Uuid::new_v4()));
    assert!(sessions.busy());
    capture_state.lock().unwrap().streaming = true;
    assert_eq!(sessions.overview().0.unwrap().phase, "streaming");
    assert!(sessions.disconnect(id));
    assert_eq!(drained.try_recv(), Ok(()));
    assert!(sessions.overview().0.is_none());
    assert!(sessions.registry.lock().unwrap().last_launch.is_none());
}

fn test_active(id: Uuid, owner: &[u8]) -> (Active, mpsc::Receiver<()>) {
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = stop.clone();
    let (finished, drained) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !worker_stop.load(Ordering::Acquire) {
            assert!(
                Instant::now() < deadline,
                "disconnect did not stop the worker"
            );
            thread::sleep(Duration::from_millis(1));
        }
        finished.send(()).unwrap();
    });
    (
        Active {
            id,
            owner: owner.to_vec(),
            address: "127.0.0.1".parse().unwrap(),
            application: DESKTOP,
            preparation: None,
            capture_state: CaptureState::new(
                Mode::parse("1280x720x30").unwrap().session_display(0),
            ),
            switches: mpsc::sync_channel(1).0,
            switching: Arc::new(AtomicBool::new(false)),
            stop,
            worker,
        },
        drained,
    )
}

pub(crate) fn start_prepared_fixture(
    sessions: &Sessions,
    owner: &[u8],
    preparation: Preparation,
) -> mpsc::Receiver<()> {
    let (mut active, drained) = test_active(Uuid::new_v4(), owner);
    active.preparation = Some(preparation);
    {
        let mut capture = active.capture_state.lock().unwrap();
        capture.output.display = preparation.display;
        capture.streaming = true;
    }
    assert!(sessions
        .registry
        .lock()
        .unwrap()
        .active
        .replace(active)
        .is_none());
    drained
}

fn test_launch(id: Uuid, owner: &[u8]) -> RetainedLaunch {
    RetainedLaunch {
        id,
        owner: owner.to_vec(),
        application: DESKTOP,
        resumable: Arc::new(AtomicBool::new(true)),
    }
}

#[test]
fn companion_operation_requires_the_live_owner_and_consumed_preparation_on_the_same_route() {
    use crate::device_access::ChannelRoute;

    let sessions = Sessions::new(PathBuf::new(), 47989, CodecSupport::AVC_ONLY, None);
    let owner = b"fixture certificate";
    let id = Uuid::new_v4();
    let request = Uuid::new_v4();
    let channel = Channel {
        owner: [41; 32],
        local: "127.0.0.1".parse().unwrap(),
        remote: "127.0.0.1".parse().unwrap(),
        route: ChannelRoute::Lan,
    };
    let rejected = || panic!("companion backend ran without a live authorized request");
    assert_eq!(
        sessions.with_prepared_session(owner, channel, request, |_, _| rejected()),
        None::<()>
    );

    let (active, drained) = test_active(id, owner);
    let capture_state = active.capture_state.clone();
    let instance = active.stop.clone();
    sessions.registry.lock().unwrap().active = Some(active);
    capture_state.lock().unwrap().streaming = true;
    // A legacy stream without a consumed display request cannot opt in
    // merely by guessing the current Host session UUID.
    assert_eq!(
        sessions.with_prepared_session(owner, channel, id, |_, _| rejected()),
        None::<()>
    );
    {
        let mut registry = sessions.registry.lock().unwrap();
        let active = registry.active.as_mut().unwrap();
        active.preparation = Some(Preparation {
            request,
            channel,
            display: 12,
        });
        active.capture_state.lock().unwrap().output.display = 12;
    }
    capture_state.lock().unwrap().streaming = false;
    assert_eq!(
        sessions.with_prepared_session(owner, channel, request, |_, _| rejected()),
        None::<()>
    );
    capture_state.lock().unwrap().streaming = true;
    let tunnel = Channel {
        route: ChannelRoute::Tunnel,
        ..channel
    };
    let other_remote = Channel {
        remote: "127.0.0.2".parse().unwrap(),
        ..channel
    };
    let other_local = Channel {
        local: "127.0.0.2".parse().unwrap(),
        ..channel
    };
    let target = Mode::parse("1920x1080x60").unwrap().session_display(12);
    for (certificate, route, candidate) in [
        (owner.as_slice(), channel, id),
        (b"another fixture certificate".as_slice(), channel, request),
        (owner.as_slice(), tunnel, request),
        (owner.as_slice(), other_remote, request),
        (owner.as_slice(), other_local, request),
    ] {
        assert_eq!(
            sessions.with_prepared_session(certificate, route, candidate, |_, _| rejected()),
            None::<()>
        );
        assert!(sessions
            .stream_mode(certificate, route, candidate, target)
            .is_none());
    }
    assert!(matches!(
        sessions.stream_mode(
            owner,
            channel,
            request,
            SessionDisplay {
                display: 22,
                ..target
            }
        ),
        Some(Err(DisplaySwitchError::OutputsChanged))
    ));
    assert!(matches!(
        sessions.stream_mode(
            owner,
            channel,
            request,
            SessionDisplay {
                width: 1921,
                ..target
            }
        ),
        Some(Err(DisplaySwitchError::InvalidMode))
    ));
    assert_eq!(
        sessions
            .display_session(owner, channel, request, None)
            .unwrap()
            .unwrap()
            .wait(),
        Ok(Mode::parse("1280x720x30").unwrap().session_display(12))
    );
    assert_eq!(
        sessions.with_prepared_session(owner, channel, request, |display, _| display),
        Some(12)
    );
    let lease = sessions
        .prepared_session_token(owner, channel, request)
        .unwrap();
    assert!(Arc::ptr_eq(&lease, &instance));
    assert_eq!(
        sessions.with_prepared_session(owner, channel, request, |_, stop| {
            stop.store(true, Ordering::Release);
            "not sent after stop"
        }),
        None
    );
    assert!(lease.load(Ordering::Acquire));
    assert!(sessions
        .prepared_session_token(owner, channel, request)
        .is_none());
    assert_eq!(drained.recv_timeout(Duration::from_secs(1)), Ok(()));
    sessions.shutdown();
}

#[test]
fn revoked_owner_cannot_resume_and_their_active_worker_is_drained() {
    let sessions = Sessions::new(PathBuf::new(), 47989, CodecSupport::AVC_ONLY, None);
    let owner = b"device certificate".to_vec();
    let (active, drained) = test_active(Uuid::new_v4(), &owner);
    {
        let mut registry = sessions.registry.lock().unwrap();
        registry.last_launch = Some(test_launch(active.id, &owner));
        registry.active = Some(active);
    }

    sessions.stop_clients(|certificate| certificate == b"another certificate");
    assert!(sessions.busy());
    assert_eq!(sessions.resume_application(&owner), Some(DESKTOP));
    assert_eq!(sessions.resume_application(b"another certificate"), None);

    sessions.stop_clients(|certificate| certificate == owner);
    assert_eq!(drained.try_recv(), Ok(()));
    assert!(!sessions.busy());
    assert!(sessions.registry.lock().unwrap().last_launch.is_none());
}

#[test]
fn cancel_waits_for_worker_teardown_before_returning() {
    let sessions = Sessions::new(PathBuf::new(), 47989, CodecSupport::AVC_ONLY, None);
    let owner = b"device certificate".to_vec();
    let other = b"another certificate".to_vec();
    let (active, drained) = test_active(Uuid::new_v4(), &owner);
    {
        let mut registry = sessions.registry.lock().unwrap();
        registry.last_launch = Some(test_launch(active.id, &owner));
        registry.active = Some(active);
    }

    assert!(!sessions.can_prepare_for(&other));
    assert!(!sessions.cancel(&other));
    assert!(sessions.busy());

    assert!(sessions.cancel(&owner));
    assert_eq!(drained.try_recv(), Ok(()));
    assert!(!sessions.busy());
    assert!(sessions.can_prepare_for(&owner));
    assert!(sessions.can_prepare_for(&other));
    assert!(sessions.registry.lock().unwrap().last_launch.is_none());
}

#[test]
fn validates_client_mode_and_session_length() {
    assert_eq!(
        Mode::parse("1280x720x60").unwrap(),
        Mode {
            width: 1280,
            height: 720,
            fps: 60
        }
    );
    assert!(Mode::parse("64x64x1").is_ok());
    assert!(Mode::parse("3840x2160x120").is_ok());
    assert!(Mode::parse("3840x2160x240").is_ok());
    assert!(Mode::parse("3840x2160x480").is_ok());
    assert!(Mode::parse("7680x4320x60").is_ok());
    assert_eq!(
        Mode::parse("1281x721x60").unwrap(),
        Mode {
            width: 1280,
            height: 720,
            fps: 60
        }
    );
    assert!(Mode::parse("62x720x30").is_err());
    assert!(Mode::parse("1280x62x30").is_err());
    assert!(Mode::parse("8194x2160x120").is_err());
    assert!(Mode::parse("3840x8194x120").is_err());
    let fps_err = Mode::parse("3840x2160x481").unwrap_err().to_string();
    assert!(fps_err.contains("unsupported video mode"));
    assert!(fps_err.contains("3840x2160@481fps"));
    assert!(Mode::parse("1280x720x60x1").is_err());
    let message = "PLAY rtsp://client/ RTSP/1.0\r\nCSeq: 7\r\nSession: Test\r\nContent-Length: 3\r\n\r\nSDP";
    let request = Request::parse(message, "Test").unwrap();
    assert_eq!(request.cseq, 7);
    assert!(Request::parse(message, "Other").is_err());
    assert!(Request::parse(&message[..message.len() - 1], "Test").is_err());
}

#[test]
fn fallback_display_requeries_main_display_after_virtual_display_churn() {
    // 1. Pinned display is never overridden even if unavailable.
    let mut main_calls = 0;
    let resolved = resolve_fallback_display(
        81,
        true,
        Duration::from_millis(50),
        Duration::from_millis(5),
        || {
            main_calls += 1;
            89
        },
        |_| false,
        |_| {},
    );
    assert_eq!(resolved, 81);
    assert_eq!(main_calls, 0);

    // 2. Current display still available returns immediately without polling.
    let mut sleeps = 0;
    let resolved = resolve_fallback_display(
        81,
        false,
        Duration::from_millis(50),
        Duration::from_millis(5),
        || 89,
        |id| id == 81,
        |_| sleeps += 1,
    );
    assert_eq!(resolved, 81);
    assert_eq!(sleeps, 0);

    // 3. Stale display ID (81) after headless WindowServer churn polls through
    // transient 0 / inactive states until the rebuilt display ID (89) is active.
    let step = std::cell::Cell::new(0u32);
    let mut sleeps = 0;
    let resolved = resolve_fallback_display(
        81,
        false,
        Duration::from_millis(500),
        Duration::from_millis(5),
        || {
            let next = step.get() + 1;
            step.set(next);
            match next {
                1 => 0,
                _ => 89,
            }
        },
        |id| id == 89 && step.get() >= 3,
        |_| sleeps += 1,
    );
    assert_eq!(resolved, 89);
    assert_eq!(step.get(), 3);
    assert_eq!(sleeps, 2);

    // 4. On timeout with no available display, returns the latest non-zero main display.
    let resolved = resolve_fallback_display(
        81,
        false,
        Duration::from_millis(15),
        Duration::from_millis(5),
        || 89,
        |_| false,
        thread::sleep,
    );
    assert_eq!(resolved, 89);
}

#[test]
fn av1_mode_bounds_enforce_svt_av1_4k_and_120fps_limits_and_clamp_aspect_preservingly() {
    assert!(Mode::parse("3840x2160x120").unwrap().av1_supported());
    assert!(Mode::parse("2160x3840x120").unwrap().av1_supported());
    assert!(!Mode::parse("5120x2880x60").unwrap().av1_supported());
    assert!(!Mode::parse("2880x5120x60").unwrap().av1_supported());
    assert!(!Mode::parse("1920x1080x144").unwrap().av1_supported());

    assert_eq!(Mode::clamp_for_av1(5120, 2880, 144), (3840, 2160, 120));
    assert_eq!(Mode::clamp_for_av1(2880, 5120, 144), (2160, 3840, 120));
    assert_eq!(Mode::clamp_for_av1(5120, 1440, 60), (3840, 1080, 60));
    assert_eq!(Mode::clamp_for_av1(1920, 1080, 60), (1920, 1080, 60));
}
