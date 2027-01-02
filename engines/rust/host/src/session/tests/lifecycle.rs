use super::{active_session, exchange_request, loopback, test_sessions, test_transport};
use crate::{
    app_lifecycle::ApplicationSession,
    diagnostics::Diagnostics,
    display_modes::DisplayModes,
    encoder_policy::Selection,
    engine_config::VideoSettings,
    media, rtsp_record,
    teardown_watchdog::SessionStop,
    Query,
};
use super::super::{
    desktop::{DesktopLease, DesktopRoute, NativeDisplay},
    finish_active_session,
    rtsp::read_request,
    Active, CancelOutcome, Registry, Sessions,
};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

#[test]
fn completed_session_is_removed_before_status_is_reported() {
    let done = Arc::new(AtomicBool::new(true));
    let sessions = test_sessions(active_session(vec![1, 2, 3], done));
    assert_eq!(sessions.status(), (None, 0));
    assert!(sessions.registry.lock().unwrap().active.is_empty());
}

#[test]
fn late_old_session_completion_cannot_prune_same_owner_reconnect() {
    let owner = vec![0xa1; 32];
    let old_done = Arc::new(AtomicBool::new(false));
    let sessions = test_sessions(active_session(owner.clone(), old_done.clone()));
    old_done.store(true, Ordering::Release);
    let new_done = Arc::new(AtomicBool::new(false));
    sessions.registry.lock().unwrap().active.push(active_session(owner.clone(), new_done.clone()));

    finish_active_session(&Arc::downgrade(&sessions.registry), &old_done);

    let registry = sessions.registry.lock().unwrap();
    let active = registry.active.first().expect("new session remains registered");
    assert_eq!(active.owner, owner);
    assert!(Arc::ptr_eq(&active.done, &new_done));
    assert!(!active.done.load(Ordering::Acquire));
}

#[test]
fn pending_session_is_not_pruned() {
    let sessions = test_sessions(active_session(
        vec![0x5a; 32],
        Arc::new(AtomicBool::new(false)),
    ));
    assert_eq!(sessions.status(), (Some(1), 0));
    assert_eq!(sessions.registry.lock().unwrap().active.len(), 1);
}

#[test]
fn native_display_never_applies_an_unavailable_explicit_output_to_the_default() {
    let request = Query::from([
        ("mode".into(), "1280x720x60".into()),
        ("sops".into(), "1".into()),
    ]);
    let config = "dd_configuration_option=verify_only";
    let default_output = VideoSettings::read(config);
    let default = NativeDisplay::for_launch(&default_output, None, false, &request).unwrap();
    assert_eq!(default.mode.unwrap().resolution, Some([1280, 720]));
    let selected_output = VideoSettings::read(&format!("{config}\noutput_name=external"));
    assert_eq!(NativeDisplay::for_launch(&selected_output, None, false, &request), None);
    assert_eq!(
        NativeDisplay::for_launch(&selected_output, Some("selected-id"), false, &request),
        Some(default),
    );
    assert_eq!(
        NativeDisplay::for_launch(&selected_output, Some("selected-id"), true, &request),
        None,
    );
}

#[test]
fn invalid_display_requests_leave_pending_recovery_alone_while_disabled_requests_revert() {
    let request = Query::from([
        ("mode".into(), "-1x720x60".into()),
        ("sops".into(), "1".into()),
    ]);
    for config in [
        "dd_configuration_option=ensure_primary",
        "dd_configuration_option=ensure_primary\ndd_resolution_option=manual\ndd_manual_resolution=invalid",
        "dd_configuration_option=ensure_primary\ndd_mode_remapping={invalid",
    ] {
        assert_eq!(
            NativeDisplay::for_launch(&VideoSettings::read(config), None, false, &request),
            None,
        );
    }
    assert_eq!(
        NativeDisplay::for_launch(&VideoSettings::read("dd_configuration_option=disabled"), None, false, &request),
        Some(NativeDisplay::default()),
    );
}

#[test]
fn desktop_admission_pins_one_output_and_resumes_after_failed_or_successful_switch() {
    let route = DesktopRoute {
        output: Some("first monitor".into()),
        display: Some(NativeDisplay { hdr: Some(true), ..Default::default() }),
        local_playback: false,
    };
    let first = DesktopLease::new(route, None);
    let group = &first.0;
    let change = first.begin_capture_change().unwrap();
    assert!(first.begin_capture_change().is_none());
    assert!(DesktopLease::share(group.clone()).is_none());
    drop(change);
    let (second, unchanged) = DesktopLease::share(group.clone()).unwrap();
    assert_eq!(unchanged.output.as_deref(), Some("first monitor"));
    assert_eq!(unchanged.display.unwrap().hdr, Some(true));
    assert!(first.begin_capture_change().is_none());
    assert!(second.begin_capture_change().is_none());
    drop(second);
    let change = first.begin_capture_change().unwrap();
    assert!(DesktopLease::share(group.clone()).is_none());
    change.switched("second monitor".into());
    let (_, current) = DesktopLease::share(group.clone()).unwrap();
    assert_eq!(current.output.as_deref(), Some("second monitor"));
    assert!(current.display.unwrap().mode.is_none());
    assert!(!current.local_playback);
    let change = first.begin_capture_change().unwrap();
    let group = Arc::downgrade(group);
    drop(first);
    assert!(group.upgrade().is_none());
    change.switched("third monitor".into());
}

#[test]
fn finishing_one_viewer_preserves_the_other_and_its_owner() {
    let first_done = Arc::new(AtomicBool::new(false));
    let first = active_session(vec![1], first_done.clone());
    let first_stop = first.stop.clone();
    first.playing.store(true, Ordering::Release);
    let second = active_session(vec![2], Arc::new(AtomicBool::new(false)));
    let second_stop = second.stop.clone();
    second.playing.store(true, Ordering::Release);
    let sessions = test_sessions(first);
    sessions.registry.lock().unwrap().active.push(second);
    assert_eq!(sessions.status(), (Some(1), 2));
    assert_eq!(sessions.cancel(&[3], Duration::ZERO), CancelOutcome::NotOwner);
    assert_eq!(sessions.cancel(&[1], Duration::ZERO), CancelOutcome::StillStopping);
    assert!(first_stop.flag().load(Ordering::Acquire));
    assert!(!second_stop.flag().load(Ordering::Acquire));

    finish_active_session(&Arc::downgrade(&sessions.registry), &first_done);
    assert_eq!(sessions.status(), (Some(1), 1));
    assert!(sessions.display_busy(&[0; 32]));
    sessions.stop_clients(|owner| owner == [2]);
    assert!(second_stop.flag().load(Ordering::Acquire));
}

#[test]
fn revoking_client_during_launch_marks_in_flight_launch_revoked() {
    let done = Arc::new(AtomicBool::new(true));
    let sessions = test_sessions(active_session(vec![9], done));
    {
        let mut reg = sessions.registry.lock().unwrap();
        reg.launching = true;
        reg.launching_owner = Some(vec![7, 8]);
        reg.launching_revoked = false;
    }
    // Revoking an unrelated client must not affect the launching owner.
    sessions.stop_clients(|owner| owner == [1, 2]);
    assert!(!sessions.registry.lock().unwrap().launching_revoked);
    // Revoking the launching owner marks launching_revoked so launch rejects before active.push.
    sessions.stop_clients(|owner| owner == [7, 8]);
    assert!(sessions.registry.lock().unwrap().launching_revoked);
}

#[test]
fn cancel_acknowledges_after_media_and_owned_application_complete() {
    let done = Arc::new(AtomicBool::new(false));
    let active = active_session(vec![1], done.clone());
    let stop = active.stop.clone();
    let app = ApplicationSession::new(active.app_id, &[1], &stop);
    let sessions = test_sessions(active);
    sessions.registry.lock().unwrap().application = Some(app.clone());

    assert_eq!(sessions.cancel(&[2], Duration::ZERO), CancelOutcome::NotOwner);
    assert!(!app.stop.load(Ordering::Acquire));
    assert_eq!(sessions.cancel(&[1], Duration::ZERO), CancelOutcome::StillStopping);
    finish_active_session(&Arc::downgrade(&sessions.registry), &done);
    assert_eq!(sessions.cancel(&[1], Duration::ZERO), CancelOutcome::StillStopping);
    app.done.store(true, Ordering::Release);
    assert_eq!(sessions.cancel(&[1], Duration::ZERO), CancelOutcome::Finished);
    assert_eq!(sessions.status(), (None, 0));
}

#[test]
fn shutdown_closes_rtsp_listener_and_cancels_incomplete_reads() {
    for complete_header in [false, true] {
        let done = Arc::new(AtomicBool::new(false));
        let active = active_session(vec![1, 2, 3], done.clone());
        let stop = active.stop.clone();
        let playing = active.playing.clone();
        let encoder = active.encoder;
        let sessions = test_sessions(active);
        let listener = sessions.registry.lock().unwrap()
            .rtsp.as_ref().unwrap().try_clone().unwrap();
        let addr = listener.local_addr().unwrap();
        let registry = Arc::downgrade(&sessions.registry);
        let transport = test_transport(loopback(), encoder);
        let key = [0x37; 16];
        let worker = thread::spawn(move || {
            let result = transport.run(
                listener,
                loopback(),
                &key,
                0,
                &stop,
                &playing,
                &Diagnostics::default(),
            );
            finish_active_session(&registry, &done);
            result
        });

        let options = exchange_request(loopback(), addr.port(), &key, 1, "OPTIONS", "/", "")
            .unwrap();
        assert!(options.starts_with("RTSP/1.0 200"));
        let mut socket = TcpStream::connect(addr).unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut record = vec![0; rtsp_record::HEADER];
        record.extend_from_slice(b"OPTIONS / RTSP/1.0\r\nCSeq: 2\r\n\r\n");
        assert!(rtsp_record::seal(&key, false, 2, &mut record));
        let sent = if complete_header { rtsp_record::HEADER + 1 } else { 8 };
        socket.write_all(&record[..sent]).unwrap();
        thread::sleep(Duration::from_millis(120));

        let started = Instant::now();
        sessions.shutdown();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(worker.join().unwrap().is_ok());
        let mut reply = Vec::new();
        match socket.read_to_end(&mut reply) {
            Ok(_) => (),
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => (),
            Err(error) => panic!("expected RTSP socket closure: {error}"),
        }
        assert!(reply.is_empty());
        assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_err());
        assert_eq!(sessions.status(), (None, 0));
        sessions.shutdown();
    }
}

#[test]
fn rtsp_record_can_span_multiple_cancellation_checks() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut tcp, _) = listener.accept().unwrap();
        read_request(&mut tcp, &[0x5a; 16]).unwrap()
    });
    let mut client = TcpStream::connect(addr).unwrap();
    let mut record = vec![0; rtsp_record::HEADER];
    record.extend_from_slice(b"OPTIONS / RTSP/1.0\r\nCSeq: 1\r\n\r\n");
    assert!(rtsp_record::seal(&[0x5a; 16], false, 1, &mut record));
    let (header, body) = record.split_at(rtsp_record::HEADER);
    client.write_all(&header[..8]).unwrap();
    thread::sleep(Duration::from_millis(80));
    client.write_all(&header[8..]).unwrap();
    thread::sleep(Duration::from_millis(80));
    client.write_all(body).unwrap();
    assert_eq!(
        server.join().unwrap(),
        (1, "OPTIONS / RTSP/1.0\r\nCSeq: 1\r\n\r\n".into())
    );
}

#[test]
fn launch_early_returns_do_not_deadlock_and_clear_reservation() {
    let rtsp = TcpListener::bind("127.0.0.1:0").unwrap();
    let sessions = Sessions {
        registry: Arc::new(Mutex::new(Registry {
            rtsp: Some(rtsp),
            ..Registry::default()
        })),
        diagnostics: Arc::new(Diagnostics::default()),
        media_udp: crate::media_udp::MediaUdp::default(),
        control_host: crate::control_transport::ControlHost::default(),
        base: 47989,
        audio_sinks: None,
        audio_route: Arc::default(),
        display_modes: DisplayModes::default(),
        fec_percentage: 20,
        ping_timeout: Duration::from_secs(10),
        input: crate::input::Settings::read(""),
        windows: Arc::default(),
        teardown_watchdog: None,
    };

    // Insert an active session owned by Client A.
    let (live, _live_rx) = media::LiveCapture::channel();
    {
        let mut reg = sessions.registry.lock().unwrap();
        reg.active.push(Active {
            session_id: uuid::Uuid::new_v4().to_string(),
            is_primary: true,
            lease: None,
            output: None,
            encoder: Selection {
                backend: crate::encoder_policy::Backend::Nvenc,
                support: crate::codec_support::CodecSupport::AVC_ONLY,
            },
            live,
            app_id: 1,
            playing: Arc::new(AtomicBool::new(true)),
            owner: b"client-a".to_vec(),
            stop: Arc::new(SessionStop::new(None)),
            done: Arc::new(AtomicBool::new(false)),
            desktop: None,
        });
    }

    let mut q = Query::default();
    q.insert("corever".to_string(), "1".to_string());
    q.insert("rikeyid".to_string(), "1".to_string());
    q.insert("rikey".to_string(), "00112233445566778899aabbccddeeff".to_string());
    let video = crate::engine_config::VideoSettings::default();
    let peer = loopback();

    // 1) Second-client /launch while Client A is active must return Ok(None) without deadlocking
    //    and must clear launching / launching_owner.
    let res = sessions
        .launch_after_encoder_check(
            b"client-b",
            None,
            &q,
            peer,
            peer,
            None,
            &video,
            false,
            1,
            None,
        )
        .unwrap();
    assert!(res.is_none());
    {
        let reg = sessions.registry.lock().unwrap();
        assert!(!reg.launching);
        assert!(reg.launching_owner.is_none());
        assert!(!reg.launching_revoked);
    }

    // 2) Early `?` failure after reservation (invalid continuousaudio) while resuming a retained
    //    app must return Err without deadlocking and must clear launching / launching_owner.
    {
        let mut reg = sessions.registry.lock().unwrap();
        reg.active.clear();
        let stop = Arc::new(SessionStop::new(None));
        reg.application = Some(ApplicationSession::new(1, b"client-b", &stop));
    }
    q.insert("continuousaudio".to_string(), "invalid".to_string());
    let err = sessions.launch_after_encoder_check(
        b"client-b",
        None,
        &q,
        peer,
        peer,
        None,
        &video,
        false,
        1,
        None,
    );
    assert!(err.is_err());
    {
        let reg = sessions.registry.lock().unwrap();
        assert!(!reg.launching);
        assert!(reg.launching_owner.is_none());
        assert!(!reg.launching_revoked);
    }
}

#[test]
fn secondary_cancel_preserves_primary_and_app_and_primary_disconnect_promotes_earliest_secondary() {
    let primary_done = Arc::new(AtomicBool::new(false));
    let mut primary = active_session(b"owner-primary".to_vec(), primary_done.clone());
    primary.session_id = "sess-primary".into();
    primary.is_primary = true;
    primary.playing.store(true, Ordering::Release);
    let primary_stop = primary.stop.clone();

    let sec1_done = Arc::new(AtomicBool::new(false));
    let mut sec1 = active_session(b"owner-sec1".to_vec(), sec1_done.clone());
    sec1.session_id = "sess-sec1".into();
    sec1.is_primary = false;
    sec1.playing.store(true, Ordering::Release);
    let sec1_stop = sec1.stop.clone();

    let sec2_done = Arc::new(AtomicBool::new(false));
    let mut sec2 = active_session(b"owner-sec2".to_vec(), sec2_done.clone());
    sec2.session_id = "sess-sec2".into();
    sec2.is_primary = false;
    sec2.playing.store(true, Ordering::Release);
    let sec2_stop = sec2.stop.clone();

    let app = ApplicationSession::new(primary.app_id, b"owner-primary", &primary_stop);
    let sessions = test_sessions(primary);
    {
        let mut reg = sessions.registry.lock().unwrap();
        reg.active.push(sec1);
        reg.active.push(sec2);
        reg.application = Some(app.clone());
    }

    // Secondary 2 cancels: must ONLY stop sec2; primary, sec1, and running app stay alive.
    assert_eq!(
        sessions.cancel_caller(b"owner-sec2", Some("sess-sec2"), Duration::ZERO),
        CancelOutcome::StillStopping
    );
    assert!(sec2_stop.flag().load(Ordering::Acquire));
    assert!(!primary_stop.flag().load(Ordering::Acquire));
    assert!(!sec1_stop.flag().load(Ordering::Acquire));
    assert!(!app.stop.load(Ordering::Acquire));
    finish_active_session(&Arc::downgrade(&sessions.registry), &sec2_done);

    // Primary disconnects while sec1 remains: sec1 is promoted to Primary and app stays alive.
    assert_eq!(
        sessions.cancel_caller(b"owner-primary", Some("sess-primary"), Duration::ZERO),
        CancelOutcome::StillStopping
    );
    assert!(primary_stop.flag().load(Ordering::Acquire));
    assert!(!sec1_stop.flag().load(Ordering::Acquire));
    assert!(!app.stop.load(Ordering::Acquire));
    finish_active_session(&Arc::downgrade(&sessions.registry), &primary_done);

    {
        let reg = sessions.registry.lock().unwrap();
        assert_eq!(reg.active.len(), 1);
        assert_eq!(reg.active[0].session_id, "sess-sec1");
        assert!(reg.active[0].is_primary, "earliest remaining secondary must be promoted to primary");
    }
    assert!(sessions.is_sole_active_primary(b"owner-sec1"));
}

#[test]
fn with_live_capture_succeeds_for_primary_when_two_sessions_active() {
    use sha2::{Digest, Sha256};

    let primary_owner = b"primary-cert".to_vec();
    let secondary_owner = b"secondary-cert".to_vec();
    let primary_lease = uuid::Uuid::new_v4().to_string();
    let secondary_lease = uuid::Uuid::new_v4().to_string();

    let mut primary = active_session(primary_owner.clone(), Arc::new(AtomicBool::new(false)));
    primary.is_primary = true;
    primary.lease = Some(primary_lease.clone());
    primary.playing.store(true, Ordering::Release);

    let mut secondary = active_session(secondary_owner.clone(), Arc::new(AtomicBool::new(false)));
    secondary.is_primary = false;
    secondary.lease = Some(secondary_lease.clone());
    secondary.playing.store(true, Ordering::Release);

    let sessions = test_sessions(primary);
    sessions.registry.lock().unwrap().active.push(secondary);

    let primary_digest: [u8; 32] = Sha256::digest(&primary_owner).into();
    let secondary_digest: [u8; 32] = Sha256::digest(&secondary_owner).into();

    // Primary's live capture calls must succeed even when 2 sessions are active.
    assert!(sessions
        .with_live_capture(&primary_lease, &primary_digest, |_| Ok(42))
        .is_ok_and(|v| v == 42));

    // Secondary must NOT pass with_live_capture (only Primary controls display topology/resize).
    assert!(sessions
        .with_live_capture(&secondary_lease, &secondary_digest, |_| Ok(()))
        .is_err());
}

#[test]
fn same_owner_quick_reconnect_without_replacesession_preempts_ghost_session_instead_of_sharing() {
    let ghost_done = Arc::new(AtomicBool::new(false));
    let mut ghost = active_session(b"client-a".to_vec(), ghost_done.clone());
    ghost.playing.store(true, Ordering::Release);
    let desktop_lease = DesktopLease::new(
        DesktopRoute {
            output: None,
            display: None,
            local_playback: false,
        },
        None,
    );
    ghost.desktop = Some(Arc::downgrade(&desktop_lease.0));
    let ghost_stop = ghost.stop.clone();

    let sessions = test_sessions(ghost);

    // Simulate ghost worker finishing once preempted via ghost_stop.request().
    let stop_watcher = {
        let ghost_stop = ghost_stop.clone();
        let ghost_done = ghost_done.clone();
        thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if ghost_stop.flag().load(Ordering::Acquire) {
                    ghost_done.store(true, Ordering::Release);
                    return true;
                }
                thread::sleep(Duration::from_millis(5));
            }
            false
        })
    };

    // Reconnect as the SAME owner `client-a` without `replacesession=1` and without `joinshared=1`
    // (using invalid `continuousaudio` to stop cleanly right after the share-vs-preempt decision).
    let mut q = Query::default();
    q.insert("corever".into(), "1".into());
    q.insert("rikeyid".into(), "1".into());
    q.insert("rikey".into(), "00112233445566778899aabbccddeeff".into());
    q.insert("continuousaudio".into(), "invalid".into());
    let video = VideoSettings::default();
    let peer = loopback();

    let res = sessions.launch_after_encoder_check(
        b"client-a",
        None,
        &q,
        peer,
        peer,
        None,
        &video,
        false,
        1,
        None,
    );
    assert!(res.is_err(), "expected post-preemption continuousaudio check error");
    assert!(
        stop_watcher.join().unwrap(),
        "same-owner reconnect must preempt and stop the stale ghost session rather than sharing"
    );
    assert!(
        sessions.registry.lock().unwrap().active().next().is_none(),
        "preempted ghost session must be pruned from registry"
    );
}
