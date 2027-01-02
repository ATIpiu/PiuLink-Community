use std::{
    io,
    net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket},
    sync::{
        atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

use socket2::{Domain, Protocol, Socket, Type};

use crate::{
    audio::AudioReceiver,
    control::ControlStream,
    live_bitrate::LiveBitrate,
    net_utils::{
        STAGE_AUDIO_STREAM_INIT, STAGE_AUDIO_STREAM_START, STAGE_CONTROL_STREAM_INIT,
        STAGE_CONTROL_STREAM_START, STAGE_INPUT_STREAM_INIT, STAGE_INPUT_STREAM_START,
        STAGE_NAME_RESOLUTION, STAGE_PLATFORM_INIT, STAGE_RTSP_HANDSHAKE, STAGE_VIDEO_STREAM_INIT,
        STAGE_VIDEO_STREAM_START,
    },
    platform,
    receive::VideoReceiver,
    rtsp::{negotiate, AndroidRtspRequest, Channel},
};

use super::{
    control::run_control_loop,
    is_generation_current,
    media::{run_audio_loop, run_video_loop, send_media_ping},
    network_handle,
    state::{AbsolutePointer, ActiveSession, CommandSender, SharedTelemetry, StartState},
    stop_session_if_generation, teardown_active_session, try_commit_active_session, StartParams,
};

fn parse_version_quad(version: &str) -> Option<[i32; 4]> {
    let mut parts = version.trim().split('.');
    Some([
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next().and_then(|s| s.parse().ok()).unwrap_or(0),
    ])
}

fn resolve_peer_addrs(host: &str, stopped: &AtomicBool) -> io::Result<Vec<SocketAddr>> {
    if stopped.load(Ordering::Acquire) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Host resolution interrupted",
        ));
    }
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, 0)]);
    }
    if trimmed.contains('%') {
        if let Ok(v6) = format!("[{trimmed}]:0").parse::<std::net::SocketAddrV6>() {
            return Ok(vec![SocketAddr::V6(v6)]);
        }
    }
    let lookup_host = trimmed.to_owned();
    let (tx, rx) = std::sync::mpsc::channel::<io::Result<Vec<SocketAddr>>>();
    thread::Builder::new()
        .name("pl-dns-resolve".into())
        .spawn(move || {
            let res = (lookup_host.as_str(), 48989u16)
                .to_socket_addrs()
                .map(|iter| iter.collect::<Vec<_>>());
            let _ = tx.send(res);
        })
        .map_err(|e| io::Error::other(format!("spawn DNS resolver failed: {e}")))?;

    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    let resolved = loop {
        if stopped.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Host resolution interrupted",
            ));
        }
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(res) => break res?,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if std::time::Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "Host resolution timed out",
                    ));
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other("DNS resolver thread disconnected"));
            }
        }
    };

    let mut addrs = Vec::with_capacity(resolved.len());
    for mut addr in resolved {
        addr.set_port(0);
        if !addrs.contains(&addr) {
            addrs.push(addr);
        }
    }
    if addrs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Host resolution returned empty",
        ));
    }
    Ok(addrs)
}

pub(super) const MEDIA_UDP_RCVBUF_BYTES: usize = 4 * 1024 * 1024;
pub(super) const MEDIA_UDP_READ_TIMEOUT: Duration = Duration::from_millis(25);

fn open_media_udp(channel: &Channel, network_handle: u64) -> io::Result<UdpSocket> {
    let domain = if channel.peer.is_ipv4() {
        Domain::IPV4
    } else {
        Domain::IPV6
    };
    let sock = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
    let _ = crate::bind_socket_to_network(&sock, network_handle);
    let _ = sock.set_recv_buffer_size(MEDIA_UDP_RCVBUF_BYTES);
    let bind_addr = if channel.peer.is_ipv4() {
        SocketAddr::from(([0, 0, 0, 0], 0))
    } else {
        SocketAddr::from(([0u16; 8], 0))
    };
    sock.bind(&bind_addr.into())?;
    sock.connect(&channel.peer.into())?;
    let udp: UdpSocket = sock.into();
    udp.set_read_timeout(Some(MEDIA_UDP_READ_TIMEOUT))?;
    Ok(udp)
}

fn classify_rtsp_error(error: &io::Error) -> i32 {
    let msg = error.to_string();
    if let Some(rest) = msg.split("failed with status ").nth(1) {
        if let Some(code_str) = rest.split_whitespace().next() {
            if let Ok(code) = code_str.parse::<i32>() {
                if (100..=599).contains(&code) {
                    return -code;
                }
            }
        }
    }
    match error.kind() {
        io::ErrorKind::TimedOut => -408,
        io::ErrorKind::ConnectionRefused
        | io::ErrorKind::HostUnreachable
        | io::ErrorKind::NetworkUnreachable => -410,
        io::ErrorKind::UnexpectedEof
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe => -411,
        io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported => {
            if msg.contains("auth failed") || msg.contains("replay") {
                -401
            } else {
                -412
            }
        }
        _ => -400,
    }
}

fn classify_control_error(error: &io::Error) -> i32 {
    match error.kind() {
        io::ErrorKind::TimedOut => -508,
        io::ErrorKind::ConnectionAborted
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::UnexpectedEof => -501,
        io::ErrorKind::PermissionDenied
        | io::ErrorKind::AddrInUse
        | io::ErrorKind::AddrNotAvailable
        | io::ErrorKind::NetworkUnreachable
        | io::ErrorKind::HostUnreachable => -502,
        _ => -500,
    }
}

#[inline]
fn emit_stage_starting(gen: u64, stage: i32) {
    if is_generation_current(gen) {
        platform::cl_stage_starting(stage);
    }
}

#[inline]
fn emit_stage_complete(gen: u64, stage: i32) {
    if is_generation_current(gen) {
        platform::cl_stage_complete(stage);
    }
}

#[inline]
fn emit_stage_failed(gen: u64, stage: i32, err: i32) {
    if is_generation_current(gen) {
        platform::cl_stage_failed(stage, err);
    }
}

pub(super) fn start_session(
    mut params: StartParams,
    tuning: Option<i32>,
    stopped: &Arc<AtomicBool>,
    session_gen: u64,
) -> i32 {
    if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen) {
        return -4;
    }
    let net_handle = network_handle();

    if params.width <= 0 || params.height <= 0 || params.fps <= 0 {
        emit_stage_starting(session_gen, STAGE_PLATFORM_INIT);
        emit_stage_failed(session_gen, STAGE_PLATFORM_INIT, -1);
        return -1;
    }
    if params.width > 1 && params.width & 1 != 0 {
        params.width &= !1;
    }
    if params.height > 1 && params.height & 1 != 0 {
        params.height &= !1;
    }
    let Some(version) = parse_version_quad(&params.app_version) else {
        emit_stage_starting(session_gen, STAGE_PLATFORM_INIT);
        emit_stage_failed(session_gen, STAGE_PLATFORM_INIT, -1);
        return -1;
    };

    // Stage 1: Platform init
    emit_stage_starting(session_gen, STAGE_PLATFORM_INIT);
    emit_stage_complete(session_gen, STAGE_PLATFORM_INIT);
    if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen) {
        return -4;
    }

    // Stage 2: Name resolution
    emit_stage_starting(session_gen, STAGE_NAME_RESOLUTION);
    let peer_addrs = match resolve_peer_addrs(&params.address, stopped) {
        Ok(addrs) => addrs,
        Err(_) => {
            let err = if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen) {
                -4
            } else {
                -2
            };
            emit_stage_failed(session_gen, STAGE_NAME_RESOLUTION, err);
            return err;
        }
    };
    if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen) {
        emit_stage_failed(session_gen, STAGE_NAME_RESOLUTION, -4);
        return -4;
    }
    emit_stage_complete(session_gen, STAGE_NAME_RESOLUTION);

    // Stage 3: Audio stream init
    emit_stage_starting(session_gen, STAGE_AUDIO_STREAM_INIT);
    emit_stage_complete(session_gen, STAGE_AUDIO_STREAM_INIT);
    if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen) {
        return -4;
    }

    // Stage 4: RTSP handshake
    emit_stage_starting(session_gen, STAGE_RTSP_HANDSHAKE);
    let requested_bitrate_kbps = params.bitrate_kbps;
    let mut live_bitrate = None;
    let mut last_rtsp_err = None;
    let mut setup_ok = None;
    for peer_addr in peer_addrs {
        let is_local_lan =
            crate::rtsp::is_local_lan_route(params.streaming_remotely, peer_addr.ip());
        let slash_initial = !is_local_lan;
        let candidate_live_bitrate = tuning.filter(|_| version[3] < 0).and_then(|tuning| {
            LiveBitrate::new_for_route(
                params.width,
                params.height,
                params.fps,
                requested_bitrate_kbps,
                tuning,
                slash_initial,
            )
        });
        let attempt_bitrate_kbps = candidate_live_bitrate
            .as_ref()
            .map_or(requested_bitrate_kbps, LiveBitrate::initial);
        let rtsp_req = AndroidRtspRequest {
            peer_addr,
            session_url: params.rtsp_session_url.as_deref(),
            key: &params.ri_aes_key,
            version,
            width: params.width,
            height: params.height,
            fps: params.fps,
            bitrate_kbps: attempt_bitrate_kbps,
            packet_size: params.packet_size,
            streaming_remotely: params.streaming_remotely,
            audio_configuration: params.audio_configuration,
            supported_video_formats: params.supported_video_formats,
            server_codec_modes: params.server_codec_modes,
            client_refresh_rate_x100: params.client_refresh_rate_x100,
            video_capabilities: params.video_capabilities,
            color_space: params.color_space,
            color_range: params.color_range,
            client_encryption_flags: 0xFFFF_FFFF, // Modern ARM64/x86_64 devices have hardware AES
            network_handle: net_handle,
        };
        match negotiate(&rtsp_req, stopped) {
            Ok(s) => {
                if candidate_live_bitrate.is_some() {
                    params.bitrate_kbps = attempt_bitrate_kbps;
                    eprintln!("PiuLink live bitrate starting at {} kbps", params.bitrate_kbps);
                }
                live_bitrate = candidate_live_bitrate;
                setup_ok = Some(s);
                break;
            }
            Err(error) => {
                eprintln!("Rust client RTSP negotiation failed for {peer_addr}: {error}");
                last_rtsp_err = Some(error);
                if stopped.load(Ordering::Acquire) {
                    break;
                }
            }
        }
    }
    let setup = match setup_ok {
        Some(s) => s,
        None => {
            let err = if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen) {
                -4
            } else {
                last_rtsp_err
                    .as_ref()
                    .map_or(-1, classify_rtsp_error)
            };
            emit_stage_failed(session_gen, STAGE_RTSP_HANDSHAKE, err);
            return err;
        }
    };
    if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen) {
        emit_stage_failed(session_gen, STAGE_RTSP_HANDSHAKE, -4);
        return -4;
    }
    emit_stage_complete(session_gen, STAGE_RTSP_HANDSHAKE);

    // Stage 5, 6, 7: Control / Video / Input stream init
    for stage in [
        STAGE_CONTROL_STREAM_INIT,
        STAGE_VIDEO_STREAM_INIT,
        STAGE_INPUT_STREAM_INIT,
    ] {
        emit_stage_starting(session_gen, stage);
        emit_stage_complete(session_gen, stage);
    }
    if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen) {
        return -4;
    }

    let video_sock = match open_media_udp(&setup.video, net_handle) {
        Ok(s) => s,
        Err(err) => {
            eprintln!(
                "pl-client-engine: connect.fail stage=video_udp peer={} os_err={:?} err={err}",
                setup.video.peer,
                err.raw_os_error()
            );
            emit_stage_starting(session_gen, STAGE_VIDEO_STREAM_START);
            emit_stage_failed(session_gen, STAGE_VIDEO_STREAM_START, -600);
            return -600;
        }
    };
    let audio_sock = match open_media_udp(&setup.audio, net_handle) {
        Ok(s) => s,
        Err(err) => {
            eprintln!(
                "pl-client-engine: connect.fail stage=audio_udp peer={} os_err={:?} err={err}",
                setup.audio.peer,
                err.raw_os_error()
            );
            emit_stage_starting(session_gen, STAGE_AUDIO_STREAM_START);
            emit_stage_failed(session_gen, STAGE_AUDIO_STREAM_START, -700);
            return -700;
        }
    };

    let mut v_ping_seq = 0u32;
    let mut a_ping_seq = 0u32;
    send_media_ping(&video_sock, setup.video.ping.as_ref(), &mut v_ping_seq);
    send_media_ping(&audio_sock, setup.audio.ping.as_ref(), &mut a_ping_seq);

    // Stage 8: Control stream start overlapped with MediaCodec/AudioTrack setup
    if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen) {
        return -4;
    }
    emit_stage_starting(session_gen, STAGE_CONTROL_STREAM_START);
    let video_key = (setup.encryption_enabled & 2 != 0).then_some(&params.ri_aes_key);
    let audio_key =
        (setup.encryption_enabled & 4 != 0).then_some((&params.ri_aes_key, params.ri_key_id));
    let (ctrl_res, video_res, audio_res) = thread::scope(|scope| {
        let ctrl_handle = thread::Builder::new()
            .name("pl-control-connect".into())
            .spawn_scoped(scope, || {
                ControlStream::connect(
                    setup.control,
                    setup.control_data,
                    &params.ri_aes_key,
                    params.ri_key_id,
                    version,
                    setup.encryption_enabled,
                    net_handle,
                    stopped,
                )
            });

        let video_res = if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen) {
            Err(-4)
        } else {
            match VideoReceiver::for_codec(video_key, setup.packet_size, version, setup.codec) {
                Some(receiver) => {
                    let dr_rc = platform::dr_setup(
                        setup.negotiated_video_format,
                        params.width,
                        params.height,
                        params.fps,
                    );
                    if dr_rc != 0 {
                        Err(dr_rc)
                    } else if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen)
                    {
                        platform::dr_stop();
                        platform::dr_cleanup();
                        Err(-4)
                    } else {
                        platform::dr_start();
                        Ok(receiver)
                    }
                }
                None => Err(-601),
            }
        };

        let audio_res = if video_res.is_ok()
            && !stopped.load(Ordering::Acquire)
            && is_generation_current(session_gen)
        {
            match AudioReceiver::open(&setup.opus, audio_key) {
                Ok(receiver) => {
                    let ar_rc = platform::ar_init(
                        params.audio_configuration,
                        setup.opus.sample_rate as i32,
                        setup.opus.samples_per_frame as i32,
                    );
                    if ar_rc != 0 {
                        Err(ar_rc)
                    } else if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen)
                    {
                        platform::ar_stop();
                        platform::ar_cleanup();
                        Err(-4)
                    } else {
                        platform::ar_start();
                        Ok(receiver)
                    }
                }
                Err(err) => {
                    eprintln!(
                        "pl-client-engine: connect.fail stage=audio_receiver sr={} ch={} spf={} err={err}",
                        setup.opus.sample_rate,
                        setup.opus.channels,
                        setup.opus.samples_per_frame
                    );
                    Err(-701)
                }
            }
        } else if video_res.is_ok() {
            Err(-4)
        } else {
            Err(0)
        };

        if video_res.is_err() || audio_res.is_err() {
            stopped.store(true, Ordering::Release);
        }

        let ctrl_res = match ctrl_handle {
            Ok(handle) => match handle.join() {
                Ok(res) => res,
                Err(panic_payload) => {
                    let msg = panic_payload
                        .downcast_ref::<&str>()
                        .copied()
                        .or_else(|| panic_payload.downcast_ref::<String>().map(String::as_str))
                        .unwrap_or("<non-string panic>");
                    eprintln!("pl-client-engine: connect.fail stage=control_connect_panic msg={msg}");
                    Err(io::Error::other(format!(
                        "Control connect worker panicked: {msg}"
                    )))
                }
            },
            Err(err) => {
                eprintln!("pl-client-engine: connect.fail stage=control_connect_spawn err={err}");
                Err(err)
            }
        };
        (ctrl_res, video_res, audio_res)
    });

    let (mut video_receiver, mut audio_receiver) = match (video_res, audio_res) {
        (Ok(video), Ok(audio)) => (video, audio),
        (Err(err), audio_res) => {
            if audio_res.is_ok() {
                platform::ar_stop();
                platform::ar_cleanup();
            }
            emit_stage_failed(session_gen, STAGE_CONTROL_STREAM_START, err);
            emit_stage_starting(session_gen, STAGE_VIDEO_STREAM_START);
            emit_stage_failed(session_gen, STAGE_VIDEO_STREAM_START, err);
            return err;
        }
        (Ok(_), Err(err)) => {
            platform::dr_stop();
            platform::dr_cleanup();
            emit_stage_failed(session_gen, STAGE_CONTROL_STREAM_START, err);
            emit_stage_starting(session_gen, STAGE_AUDIO_STREAM_START);
            emit_stage_failed(session_gen, STAGE_AUDIO_STREAM_START, err);
            return err;
        }
    };

    let mut control = match ctrl_res {
        Ok(c) => {
            emit_stage_complete(session_gen, STAGE_CONTROL_STREAM_START);
            c
        }
        Err(error) => {
            platform::ar_stop();
            platform::ar_cleanup();
            platform::dr_stop();
            platform::dr_cleanup();
            eprintln!("Rust client control connection failed: {error}");
            let err = if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen) {
                -4
            } else {
                classify_control_error(&error)
            };
            emit_stage_failed(session_gen, STAGE_CONTROL_STREAM_START, err);
            return err;
        }
    };

    // Stage 9: Video stream start (configure MediaCodec)
    emit_stage_starting(session_gen, STAGE_VIDEO_STREAM_START);
    emit_stage_complete(session_gen, STAGE_VIDEO_STREAM_START);

    // Stage 10: Audio stream start (configure AudioTrack + Opus decoder)
    emit_stage_starting(session_gen, STAGE_AUDIO_STREAM_START);
    emit_stage_complete(session_gen, STAGE_AUDIO_STREAM_START);

    // Stage 11: Input stream start
    emit_stage_starting(session_gen, STAGE_INPUT_STREAM_START);
    emit_stage_complete(session_gen, STAGE_INPUT_STREAM_START);

    if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen) {
        platform::dr_stop();
        platform::ar_stop();
        platform::dr_cleanup();
        platform::ar_cleanup();
        return -4;
    }

    let (cmd_tx, cmd_rx) = CommandSender::channel();
    let telemetry = Arc::new(SharedTelemetry {
        video_progress: Mutex::new(None),
        rtt_packed: AtomicU64::new(u64::MAX),
        piulink_acks: [
            AtomicI32::new(-1),
            AtomicI32::new(-1),
            AtomicI32::new(-1),
            AtomicI32::new(-1),
            AtomicI32::new(-1),
            AtomicI32::new(0),
            AtomicI32::new(-1),
            AtomicI32::new(-1),
        ],
        video_frames_seen: AtomicU32::new(0),
        video_frames_decoded: AtomicU32::new(0),
        decode_needs_idr: AtomicBool::new(false),
        idr_req_sent: AtomicU64::new(0),
        idr_req_failed: AtomicU64::new(0),
        decode_q_consumer_drops: AtomicU64::new(0),
        bitrate_sample: live_bitrate.as_ref().map(|_| Mutex::new(None)),
        sunshine: version[3] < 0,
        modern_gen5: version[0] >= 5,
        feature_flags: setup.sunshine_feature_flags,
        pen_buttons: Mutex::new(0),
        pad_state: Mutex::new([(0, 0, false); 16]),
        absolute_pointer: Mutex::new(AbsolutePointer::default()),
    });
    let terminated_latch = Arc::new(AtomicBool::new(false));
    let start_gate = Arc::new((Mutex::new(StartState::Pending), std::sync::Condvar::new()));

    // Spawn Video Receiver Thread
    let video_stop = Arc::clone(stopped);
    let video_cmd = cmd_tx.clone();
    let video_tel = Arc::clone(&telemetry);
    let video_term = Arc::clone(&terminated_latch);
    let video_gate = Arc::clone(&start_gate);
    let v_ping_token = setup.video.ping;
    let codec = setup.codec;
    let is_hdr_stream = (setup.negotiated_video_format & 0xAA00) != 0;
    let video_thread = match thread::Builder::new()
        .name("pl-video-rx".into())
        .spawn(move || {
            run_video_loop(
                video_sock,
                v_ping_token,
                v_ping_seq,
                &mut video_receiver,
                codec,
                is_hdr_stream,
                video_stop,
                video_cmd,
                video_tel,
                video_term,
                video_gate,
            );
        }) {
        Ok(t) => t,
        Err(err) => {
            eprintln!("pl-client-engine: failed to spawn pl-video-rx: {err}");
            stopped.store(true, Ordering::Release);
            {
                let mut state = start_gate.0.lock().unwrap_or_else(|e| e.into_inner());
                *state = StartState::Aborted;
                start_gate.1.notify_all();
            }
            platform::dr_stop();
            platform::dr_cleanup();
            platform::ar_stop();
            platform::ar_cleanup();
            return -10;
        }
    };

    // Spawn Audio Receiver Thread
    let audio_stop = Arc::clone(stopped);
    let a_ping_token = setup.audio.ping;
    let pcm_samples_cap = setup.opus.samples_per_frame * setup.opus.channels;
    let audio_thread = match thread::Builder::new()
        .name("pl-audio-rx".into())
        .spawn(move || {
            run_audio_loop(
                audio_sock,
                a_ping_token,
                a_ping_seq,
                &mut audio_receiver,
                pcm_samples_cap,
                audio_stop,
            );
        }) {
        Ok(t) => t,
        Err(err) => {
            eprintln!("pl-client-engine: failed to spawn pl-audio-rx: {err}");
            stopped.store(true, Ordering::Release);
            {
                let mut state = start_gate.0.lock().unwrap_or_else(|e| e.into_inner());
                *state = StartState::Aborted;
                start_gate.1.notify_all();
            }
            let _ = video_thread.join();
            platform::dr_stop();
            platform::dr_cleanup();
            platform::ar_stop();
            platform::ar_cleanup();
            return -10;
        }
    };

    // Spawn Control & Input Worker Thread
    let ctrl_stop = Arc::clone(stopped);
    let ctrl_tel = Arc::clone(&telemetry);
    let ctrl_term = Arc::clone(&terminated_latch);
    let ctrl_gate = Arc::clone(&start_gate);
    let control_thread = match thread::Builder::new()
        .name("pl-control".into())
        .spawn(move || {
            run_control_loop(
                &mut control,
                cmd_rx,
                ctrl_stop,
                ctrl_tel,
                ctrl_term,
                ctrl_gate,
                live_bitrate,
            );
        }) {
        Ok(t) => t,
        Err(err) => {
            eprintln!("pl-client-engine: failed to spawn pl-control: {err}");
            stopped.store(true, Ordering::Release);
            {
                let mut state = start_gate.0.lock().unwrap_or_else(|e| e.into_inner());
                *state = StartState::Aborted;
                start_gate.1.notify_all();
            }
            let _ = video_thread.join();
            let _ = audio_thread.join();
            platform::dr_stop();
            platform::dr_cleanup();
            platform::ar_stop();
            platform::ar_cleanup();
            return -10;
        }
    };

    let candidate_session = ActiveSession {
        stopped: Arc::clone(stopped),
        start_gate: Arc::clone(&start_gate),
        cmd_tx,
        telemetry,
        control_thread: Some(control_thread),
        video_thread: Some(video_thread),
        audio_thread: Some(audio_thread),
    };

    if let Err(uncommitted) = try_commit_active_session(session_gen, candidate_session) {
        teardown_active_session(uncommitted);
        return -4;
    }

    if stopped.load(Ordering::Acquire) || !is_generation_current(session_gen) {
        stop_session_if_generation(session_gen);
        return -4;
    }
    platform::cl_connection_started();
    let aborted_during_callback =
        stopped.load(Ordering::Acquire) || !is_generation_current(session_gen);
    if let Ok(mut state) = start_gate.0.lock() {
        if *state == StartState::Pending {
            *state = if aborted_during_callback {
                StartState::Aborted
            } else {
                StartState::Started
            };
            start_gate.1.notify_all();
        }
    }
    if aborted_during_callback || stopped.load(Ordering::Acquire) || !is_generation_current(session_gen) {
        stop_session_if_generation(session_gen);
        return -4;
    }
    0
}
