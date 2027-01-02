use super::{
    capture::{Capture, Refresh},
    encoder_path,
    sender::{copy_video_payload, Sender, VideoTx},
    source::{order_capture_sources, DesktopSource, EncoderInput},
    AnnounceFailure, Mode, TEST_STEREO_SDP as SDP,
};
use crate::{
    codec::Codec,
    colorspace::WgcMode,
    encoded_frame::EncodedFrame,
    encoder_policy::{Backend, Selection},
    video_cipher::VideoCipher,
};
use std::{
    net::UdpSocket,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[test]
fn video_tx_confirms_socket_write_before_committing_keyframe() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let target = UdpSocket::bind("127.0.0.1:0").unwrap();
    target.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let epoch = Instant::now();
    let sender = Sender {
        source: socket.local_addr().unwrap().ip(),
        timer: crate::network_send::Timer::open().unwrap(),
        next_frame_start: epoch,
        epoch,
        last_presentation: epoch,
        seq: 0,
        frame: 1,
        cipher: VideoCipher::new(&[0u8; 16]).unwrap(),
        slab: Vec::new(),
        uso_supported: None,
    };
    let mut tx = VideoTx::spawn(sender, socket).unwrap();
    let mode = Mode::from_sdp(SDP, None, None).unwrap();
    let frame = || EncodedFrame {
        data: vec![0, 0, 1, 0x65, 1],
        key: true,
        recovered: false,
        native_index: None,
        skipped_before: 0,
        pts: None,
        rate_ack: None,
        target_update: None,
    };
    tx.enqueue(target.local_addr().unwrap(), frame(), None, mode, true).unwrap();
    assert!(target.recv(&mut [0u8; 1472]).unwrap() > 0);
    let previous = tx.frame;
    assert!(tx.enqueue("[::1]:1".parse().unwrap(), frame(), None, mode, true).is_err());
    assert_eq!(tx.frame, previous);

    // A recovery keyframe with locally-dropped pre-IDR frames keeps wire frame
    // numbers contiguous so receivers do not record false network frame loss.
    let mut recovery_idr = frame();
    recovery_idr.skipped_before = 37;
    assert_eq!(tx.next_wire_frame(&recovery_idr).unwrap(), previous + 1);
    let mut non_key = frame();
    non_key.key = false;
    non_key.skipped_before = 3;
    assert_eq!(tx.next_wire_frame(&non_key).unwrap(), previous + 4);
}

#[test]
fn native_queue_overflow_requests_one_idr_during_client_cooldown() {
    let (producer, frames) = crate::capture_queue::channel(1);
    let frame = |key| EncodedFrame {
        data: vec![0],
        key,
        recovered: false,
        native_index: None,
        skipped_before: 0,
        pts: None,
        rate_ack: None,
        target_update: None,
    };
    let mut control = vec![];
    let mut refresh = Refresh::default();
    refresh.request_native_idr(&mut control);
    producer.push(frame(true));
    producer.push(frame(false));
    assert!(!refresh.can_request());
    refresh.recover_native_queue(&frames, &mut control);
    producer.push(frame(false));
    refresh.recover_native_queue(&frames, &mut control);
    assert_eq!(control, b"idr\nidr\n");
    producer.push(frame(true));
    assert_eq!(frames.try_recv().unwrap().skipped_before, 3);
}

#[test]
fn b203_refresh_native_candidate_overflow_re_requests_idr_and_switches() {
    use super::source::{CaptureChild, MockPipe};
    use std::sync::{Arc, Mutex};

    let make_frame = |index, key| EncodedFrame {
        data: vec![index as u8],
        key,
        recovered: false,
        native_index: Some(index),
        skipped_before: 0,
        pts: None,
        rate_ack: None,
        target_update: None,
    };

    let make_capture = |source: DesktopSource, frames: crate::capture_queue::Receiver| {
        let pipe_buf = Arc::new(Mutex::new(Vec::new()));
        let capture = Capture {
            child: CaptureChild::Mock(MockPipe(Arc::clone(&pipe_buf))),
            last_sent: None,
            rate_request: None,
            queued_rate_requests: std::collections::VecDeque::new(),
            desktop: None,
            shared: None,
            hardware: None,
            cursor_visible: true,
            secure_desktop: false,
            source,
            output_id: Some("DISPLAY-1".into()),
            hdr: None,
            first: None,
            clock: None,
            frames,
        };
        (capture, pipe_buf)
    };

    let native = DesktopSource::Native {
        method: "wgc",
        index: 0,
        monitor: 0,
    };
    let (_active_tx, active_rx) = crate::capture_queue::channel(2);
    let (mut active, _) = make_capture(native.clone(), active_rx);

    let (cand_tx, cand_rx) = crate::capture_queue::channel(2);
    let (candidate, cand_stdin) = make_capture(native, cand_rx);

    let mut refresh = Refresh {
        pending: Some(candidate),
        attempted: Some(Instant::now()),
        ..Refresh::default()
    };

    // Candidate produces initial keyframe + 2 interframes while consumer is briefly paused,
    // overflowing the 2-frame queue (30fps capacity).
    assert!(cand_tx.push(make_frame(0, true)));
    assert!(cand_tx.push(make_frame(1, false)));
    assert!(cand_tx.push(make_frame(2, false)));

    // Polling must detect the overflowed candidate queue and actively re-request an IDR.
    refresh.poll(&mut active);
    assert_eq!(
        *cand_stdin.lock().unwrap(),
        b"idr\n",
        "B203: overflowed native candidate encoder must be sent an IDR request"
    );

    // Once the candidate emits the new IDR, polling must switch active to the candidate.
    assert!(cand_tx.push(make_frame(3, true)));
    refresh.poll(&mut active);
    assert!(refresh.pending.is_none());
    assert_eq!(active.first.as_ref().and_then(|f| f.native_index), Some(3));
}

#[test]
fn b203_refresh_non_native_candidate_overflow_retains_initial_keyframe() {
    use super::source::{CaptureChild, MockPipe};
    use std::sync::{Arc, Mutex};

    let make_frame = |index, key| EncodedFrame {
        data: vec![index as u8],
        key,
        recovered: false,
        native_index: Some(index),
        skipped_before: 0,
        pts: None,
        rate_ack: None,
        target_update: None,
    };

    let make_capture = |source: DesktopSource, frames: crate::capture_queue::Receiver| Capture {
        child: CaptureChild::Mock(MockPipe(Arc::new(Mutex::new(Vec::new())))),
        last_sent: None,
        rate_request: None,
        queued_rate_requests: std::collections::VecDeque::new(),
        desktop: None,
        shared: None,
        hardware: None,
        cursor_visible: true,
        secure_desktop: false,
        source,
        output_id: Some("DISPLAY-1".into()),
        hdr: None,
        first: None,
        clock: None,
        frames,
    };

    let wgc = DesktopSource::GraphicsCapture {
        index: 0,
        monitor: 0,
        color: WgcMode::Sdr,
    };
    let (_active_tx, active_rx) = crate::capture_queue::channel(2);
    let mut active = make_capture(wgc.clone(), active_rx);

    let (cand_tx, cand_rx) = crate::capture_queue::channel(2);
    let candidate = make_capture(wgc, cand_rx);

    let mut refresh = Refresh {
        attempted: Some(Instant::now()),
        ..Refresh::default()
    };
    refresh.install_pending(candidate);

    // Candidate produces initial keyframe + 2 interframes before poll runs (overflowing cap=2).
    assert!(cand_tx.push(make_frame(0, true)));
    assert!(cand_tx.push(make_frame(1, false)));
    assert!(cand_tx.push(make_frame(2, false)));

    refresh.poll(&mut active);
    assert!(
        refresh.pending.is_none(),
        "B203: non-native candidate must retain its unread initial keyframe across overflow"
    );
    let switched = active.first.as_ref().expect("switched keyframe missing");
    assert!(switched.key);
    assert_eq!(switched.native_index, Some(0));
}

#[test]
fn video_payload_matches_contiguous_frame_at_shard_boundaries() {
    let header = [1, 2, 3, 4, 5, 6, 7, 8];
    let access_unit = [9, 10, 11, 12, 13, 14, 15, 16, 17];
    for au_len in 0..=access_unit.len() {
        let au = &access_unit[..au_len];
        let frame = [&header[..], au].concat();
        for capacity in 1..=frame.len() + 1 {
            for (index, expected) in frame.chunks(capacity).enumerate() {
                let mut shard = vec![0; capacity];
                copy_video_payload(&mut shard, index * capacity, &header, au);
                assert_eq!(&shard[..expected.len()], expected);
                assert!(shard[expected.len()..].iter().all(|&byte| byte == 0));
            }
        }
    }
}

#[test]
fn announce_failure_statuses_are_typed_and_keep_unsupported_at_461() {
    assert_eq!(
        super::announce_failure_code(&anyhow::Error::new(AnnounceFailure::BadRequest)),
        400
    );
    assert_eq!(
        super::announce_failure_reason(&anyhow::Error::new(AnnounceFailure::BadRequest)),
        "bad_request"
    );
    assert_eq!(
        super::announce_failure_code(&anyhow::Error::new(AnnounceFailure::Forbidden)),
        403
    );
    assert_eq!(
        super::announce_failure_reason(&anyhow::Error::new(AnnounceFailure::Forbidden)),
        "encryption_required"
    );
    assert_eq!(
        super::announce_failure_code(&anyhow::anyhow!("unsupported video codec (offer=1)")),
        461
    );
    assert_eq!(
        super::announce_failure_reason(&anyhow::anyhow!("unsupported video codec (offer=1)")),
        "unsupported_codec"
    );
    assert_eq!(
        super::announce_failure_reason(&anyhow::anyhow!("unsupported 10-bit video mode (hdr=1)")),
        "unsupported_hdr_10bit"
    );
    assert_eq!(
        super::announce_failure_reason(&anyhow::anyhow!("unsupported chroma sampling mode (chroma=1)")),
        "unsupported_chroma_444"
    );
    assert_eq!(
        super::announce_failure_reason(&anyhow::anyhow!("unsupported audio channel count (channels=6)")),
        "unsupported_audio_channels"
    );
    assert_eq!(
        super::announce_failure_reason(&anyhow::anyhow!("announced mode differs from launch")),
        "launch_mode_mismatch"
    );
}

#[test]
#[ignore = "requires a Windows desktop, NVENC and FFmpeg with trace_headers"]
fn h264_sequence_respects_announced_reference_limit() {
    let dir = tempfile::tempdir().unwrap();
    let sample = dir.path().join("desktop.h264");
    for limit in [1, 3] {
        let sdp = SDP.replace(
            "maxNumReferenceFrames:1",
            &format!("maxNumReferenceFrames:{limit}"),
        );
        let mode = Mode::from_sdp(&sdp, None, None).unwrap();
        let (mut capture, _) = Capture::start(mode, None, Some("wgc"), None, None, None).unwrap();
        assert!(matches!(capture.source, DesktopSource::Native { .. }));
        std::fs::write(&sample, capture.first.take().unwrap().data).unwrap();
        drop(capture);
        let result = Command::new(encoder_path().unwrap())
            .args(["-hide_banner", "-f", "h264", "-i"])
            .arg(&sample)
            .args(["-c:v", "copy", "-bsf:v", "trace_headers", "-f", "null", "-"])
            .output()
            .unwrap();
        assert!(result.status.success());
        let log = String::from_utf8_lossy(&result.stderr);
        for field in ["max_num_ref_frames", "max_dec_frame_buffering"] {
            let mut observed = log
                .lines()
                .filter(|line| line.split_whitespace().any(|word| word == field))
                .map(|line| {
                    line.split_whitespace()
                        .last()
                        .unwrap()
                        .parse::<u32>()
                        .unwrap()
                });
            let first = observed.next().expect("missing H.264 header field");
            assert_eq!(first, limit);
            assert!(observed.all(|value| value == first));
            println!("H264_REFERENCE_LIMIT {limit} {field} {first}");
        }
    }
}

#[test]
#[ignore = "requires an HDR desktop on output 0, NVENC AV1 and the installed capture helper"]
fn native_av1_sequence_header_carries_negotiated_sdr_colors() {
    let dir = tempfile::tempdir().unwrap();
    let sample = dir.path().join("desktop.obu");
    for csc in 0..4 {
        let sdp = SDP
            .replace("encoderCscMode:3", &format!("encoderCscMode:{csc}"))
            .replace("Format:0", "Format:2");
        let mode = Mode::from_sdp(&sdp, None, None).unwrap();
        let (mut capture, _) = Capture::start(mode, None, Some("ddx"), None, None, None).unwrap();
        assert!(matches!(
            capture.source,
            DesktopSource::Duplication { .. }
                | DesktopSource::Native {
                    method: "scrgb",
                    ..
                }
        ));
        let frame = capture.first.take().unwrap();
        drop(capture);
        std::fs::write(&sample, frame.data).unwrap();
        let result = Command::new(encoder_path().unwrap())
            .args(["-hide_banner", "-f", "obu", "-i"])
            .arg(&sample)
            .args(["-c:v", "copy", "-bsf:v", "trace_headers", "-f", "null", "-"])
            .output()
            .unwrap();
        assert!(result.status.success());
        let log = String::from_utf8_lossy(&result.stderr);
        let standard = if csc < 2 { 6 } else { 1 };
        for (field, value) in [
            ("color_primaries", standard),
            ("transfer_characteristics", standard),
            ("matrix_coefficients", standard),
            ("color_range", csc & 1),
        ] {
            let values: Vec<_> = log
                .lines()
                .filter(|l| l.split_whitespace().any(|s| s == field))
                .map(|l| l.split_whitespace().last().unwrap())
                .collect();
            assert!(
                !values.is_empty() && values.iter().all(|&v| v == value.to_string()),
                "CSC {csc}: {field} = {values:?}"
            );
        }
    }
}

#[test]
#[ignore = "requires an interactive Windows desktop and the bundled FFmpeg"]
fn refresh_starts_a_decodable_gop_on_the_selected_desktop() {
    let mode = Mode::from_sdp(
        &SDP.replace("encoderCscMode:3", "encoderCscMode:2"),
        None,
        None,
    )
    .unwrap();
    let (mut capture, _) = Capture::start(mode, None, None, None, None, None).unwrap();
    assert!(capture.first.take().unwrap().key);
    let old_pid = capture.child.id();
    let mut refresh = Refresh::default();
    refresh.request(mode, &capture);
    let pending = refresh.pending.as_ref().unwrap().child.id();
    refresh.request(mode, &capture);
    assert_eq!(refresh.pending.as_ref().unwrap().child.id(), pending);
    let deadline = Instant::now() + Duration::from_secs(3);
    while capture.child.id() == old_pid && Instant::now() < deadline {
        refresh.poll(&mut capture);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(capture.child.id(), pending);
    assert!(capture.first.take().unwrap().key);
    let next = capture.frames.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(!next.key);
}

#[test]
#[ignore = "requires an interactive Windows desktop, WGC and native NVENC"]
fn saturated_desktop_capture_resumes_with_an_independent_picture() {
    for format in ["1", "2"] {
        let mode = Mode::from_sdp(
            &SDP.replace("bitStreamFormat:0", &format!("bitStreamFormat:{format}"))
                .replace("encoderCscMode:3", "encoderCscMode:2"),
            None,
            None,
        )
        .unwrap();
        let (mut capture, _) = Capture::start(mode, None, Some("wgc"), None, None, None).unwrap();
        assert!(capture.native_rate());
        let first = capture.first.take().unwrap();
        assert!(first.key);

        // Let the real encoder fill the queue without advancing the sender.
        let deadline = Instant::now() + Duration::from_secs(2);
        while !capture.frames.take_keyframe_request() {
            assert!(Instant::now() < deadline, "capture queue did not overflow");
            thread::sleep(Duration::from_millis(5));
        }
        let mut refresh = Refresh::default();
        let requested = Instant::now();
        refresh.client_request(mode, &mut capture);
        let key = capture.frames.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(key.key);
        assert!(key.skipped_before >= 4);
        let following = capture.frames.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(!following.key && following.skipped_before == 0);
        assert_eq!(
            following.native_index,
            key.native_index.map(|index| index + 1)
        );
        let recovery_ms = requested.elapsed().as_millis();

        // A fresh decoder must decode both pictures without any of the discarded GOP.
        let demuxer = if mode.codec == Codec::Av1 { "obu" } else { "hevc" };
        let mut decoder = Command::new(encoder_path().unwrap())
            .args([
                "-nostdin",
                "-v",
                "error",
                "-xerror",
                "-f",
                demuxer,
                "-i",
                "pipe:0",
                "-frames:v",
                "2",
                "-f",
                "framemd5",
                "pipe:1",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        {
            use std::io::Write;
            let mut input = decoder.stdin.take().unwrap();
            input.write_all(&key.data).unwrap();
            input.write_all(&following.data).unwrap();
        }
        let decoded = decoder.wait_with_output().unwrap();
        assert!(
            decoded.status.success(),
            "{}",
            String::from_utf8_lossy(&decoded.stderr)
        );
        let digest = String::from_utf8(decoded.stdout).unwrap();
        assert!(digest.contains("1280x720"));
        assert_eq!(
            digest.lines().filter(|line| line.starts_with("0,")).count(),
            2
        );
        eprintln!(
            "{} recovered after {} discarded frames in {recovery_ms} ms",
            mode.codec.format(),
            key.skipped_before,
        );
    }
}

#[test]
#[ignore = "requires the Windows desktop and packaged HEVC codecs"]
fn hevc_hardware_and_software_produce_decodable_access_units() {
    use std::io::Write;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    let mode = Mode::from_sdp(&SDP.replace("Format:0", "Format:1"), None, None).unwrap();
    let exe = encoder_path().unwrap();
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.unwrap();
    let output = unsafe {
        factory
            .EnumAdapters1(0)
            .unwrap()
            .EnumOutputs(0)
            .unwrap()
            .GetDesc()
    }
    .unwrap();
    for (encoder, main10, chroma444) in [
        (Backend::Nvenc, false, false),
        (Backend::Software, false, false),
        (Backend::Software, false, true),
        (Backend::Software, true, false),
        (Backend::Software, true, true),
    ] {
        let mut mode = mode;
        mode.encoder = encoder;
        mode.main10 = main10;
        mode.chroma444 = chroma444;
        let capture = Capture::spawn(
            mode,
            &exe,
            &DesktopSource::GraphicsCapture {
                index: 0,
                monitor: output.Monitor.0 as usize,
                color: WgcMode::Sdr,
            },
            false,
            false,
            EncoderInput::Standard,
            None,
        )
        .unwrap();
        let first = capture.frames.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(first.key && mode.codec.random_access(&first.data));
        if encoder == Backend::Software && !chroma444 && !main10 {
            let first_payload = &first.data[..first.data.len().min(mode.packet as usize - 24)];
            assert!(
                first_payload.windows(5).any(|nal| {
                    nal[..3] == [0, 0, 1]
                        && crate::annexb::header_kind(nal[3], true)
                            == crate::annexb::Kind::Reference
                }),
                "HEVC keyframe has no picture start in its first video payload"
            );
        }
        let mut bytes = first.data;
        bytes.extend(
            capture
                .frames
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .data,
        );
        let mut decoder = Command::new(&exe)
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "hevc",
                "-i",
                "pipe:0",
                "-frames:v",
                "2",
                "-f",
                "framemd5",
                "pipe:1",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        decoder.stdin.take().unwrap().write_all(&bytes).unwrap();
        let result = decoder.wait_with_output().unwrap();
        assert!(result.status.success());
        let frames = String::from_utf8(result.stdout).unwrap();
        assert!(frames.contains("1280x720"));
        let sizes: Vec<_> = frames
            .lines()
            .filter(|s| s.starts_with("0,"))
            .map(|line| line.split(',').nth(4).unwrap().trim().parse::<u32>().unwrap())
            .collect();
        let size = mode.width * mode.height * 3 / if chroma444 { 1 } else { 2 };
        let size = if main10 { size * 2 } else { size };
        assert_eq!(sizes, [size, size]);
    }
}

#[test]
#[ignore = "requires an interactive Windows desktop, AV1 NVENC and the shipped codecs"]
fn av1_recovers_from_unavailable_graphics_capture_at_the_negotiated_size() {
    use std::io::Write;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.unwrap();
    let output = unsafe {
        factory
            .EnumAdapters1(0)
            .unwrap()
            .EnumOutputs(0)
            .unwrap()
            .GetDesc()
    }
    .unwrap();
    let mode = Mode::from_sdp(
        &SDP.replace("Format:0", "Format:2")
            .replace("ViewportHt:720", "ViewportHt:800"),
        None,
        None,
    )
    .unwrap();
    let exe = encoder_path().unwrap();
    let mut capture = Capture::try_sources(
        mode,
        &exe,
        &[
            &DesktopSource::Native {
                method: "wgc",
                index: 0,
                monitor: 0,
            },
            &DesktopSource::GraphicsCapture {
                index: 0,
                monitor: 0,
                color: WgcMode::Sdr,
            },
            &DesktopSource::Gdi {
                monitor: output.Monitor.0 as usize,
                name: output.DeviceName,
            },
        ],
        None,
        false,
        false,
        None,
    )
    .unwrap();
    assert!(matches!(capture.source, DesktopSource::Gdi { .. }));
    let first = capture.first.take().unwrap();
    assert!(first.key);
    let mut decoder = Command::new(exe)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "obu",
            "-i",
            "pipe:0",
            "-frames:v",
            "1",
            "-f",
            "framemd5",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    decoder
        .stdin
        .take()
        .unwrap()
        .write_all(&first.data)
        .unwrap();
    let result = decoder.wait_with_output().unwrap();
    assert!(result.status.success());
    assert!(String::from_utf8(result.stdout)
        .unwrap()
        .contains("1280x800"));
}

#[test]
fn accepts_encrypted_avc_and_rejects_unsupported_offers() {
    let mode = Mode::from_sdp(SDP, None, None).unwrap();
    assert_eq!(mode.min_fec, 0);
    let hdr_avc = format!("{SDP}a=x-nv-video[0].dynamicRangeMode:1\r\n");
    assert!(Mode::from_sdp(&hdr_avc, None, None).is_err());
    let software_sdr = Selection {
        backend: Backend::Software,
        support: crate::codec_support::CodecSupport {
            hevc: 2,
            ..crate::codec_support::CodecSupport::AVC_ONLY
        },
    };
    let hevc = SDP.replace("Format:0", "Format:1");
    let selected = Mode::negotiate(
        &hevc,
        None,
        None,
        software_sdr,
        crate::stream_budget::DEFAULT_FEC_PERCENT,
    )
    .unwrap();
    assert_eq!(selected.encoder, Backend::Software);
    let hdr_hevc = hdr_avc.replace("Format:0", "Format:1");
    assert!(Mode::negotiate(
        &hdr_hevc,
        None,
        None,
        software_sdr,
        crate::stream_budget::DEFAULT_FEC_PERCENT,
    )
    .is_err());
    let av1 = SDP.replace("Format:0", "Format:2");
    assert!(Mode::negotiate(
        &av1,
        None,
        None,
        software_sdr,
        crate::stream_budget::DEFAULT_FEC_PERCENT,
    )
    .is_err());
    let invalid_chroma = format!("{SDP}a=x-ss-video[0].chromaSamplingType:2\r\n");
    assert!(Mode::from_sdp(&invalid_chroma, None, None).is_err());
    let negotiated = format!("{SDP}a=x-nv-vqos[0].fec.minRequiredFecPackets:2\r\n");
    assert_eq!(Mode::from_sdp(&negotiated, None, None).unwrap().min_fec, 2);
    assert!(
        Mode::from_sdp(&negotiated.replace("Packets:2", "Packets:-1"), None, None).is_err()
    );
    assert!(mode.check_launch(Some("1280x720x30")).is_ok());
    assert!(mode.check_launch(Some("1280x720x60")).is_err());
    for (launch_fps, stream_fps) in [(60, 59), (90, 89), (120, 119)] {
        let sdp = SDP.replace("maxFPS:30", &format!("maxFPS:{stream_fps}"));
        let rounded = Mode::from_sdp(&sdp, None, None).unwrap();
        assert!(
            rounded
                .check_launch(Some(&format!("1280x720x{launch_fps}")))
                .is_ok(),
            "expected {stream_fps} FPS stream to match {launch_fps} FPS launch"
        );
        // Must reject >1 FPS delta below launch
        assert!(
            rounded
                .check_launch(Some(&format!("1280x720x{}", launch_fps + 1)))
                .is_err(),
            "expected {stream_fps} FPS stream to reject {} FPS launch",
            launch_fps + 1
        );
        // Must reject stream FPS exceeding launch FPS
        assert!(
            rounded
                .check_launch(Some(&format!("1280x720x{}", stream_fps - 1)))
                .is_err(),
            "expected {stream_fps} FPS stream to reject {} FPS launch",
            stream_fps - 1
        );
        // Must still enforce exact width/height security checks
        assert!(
            rounded
                .check_launch(Some(&format!("1920x1080x{launch_fps}")))
                .is_err(),
            "expected resolution mismatch to be rejected"
        );
    }
    assert_eq!(
        (mode.width, mode.height, mode.fps, mode.packet),
        (1280, 720, 30, 1024)
    );
    for (from, to) in [
        ("Enabled:7", "Enabled:3"),
        ("Format:0", "Format:3"),
        ("Wd:1280", "Wd:1279"),
        ("Size:1024", "Size:16"),
        ("maxFPS", "missing"),
    ] {
        assert!(Mode::from_sdp(&SDP.replace(from, to), None, None).is_err());
    }
}

#[test]
fn announce_checks_444_at_the_requested_bit_depth() {
    let mut probe = crate::encoder_policy::Probe {
        avc: true, hevc: 3, av1: 3,
        yuv444: [true; 3], ..Default::default()
    };
    let select = |probe| crate::encoder_policy::select(Some("nvenc"), 0, 0, |_| probe).unwrap();
    for (codec, sdr_flag, hdr_flag) in [(1, 0x80000, 0x100000), (2, 0x200000, 0x400000)] {
        let encoder = select(probe);
        assert_ne!(encoder.support.flags() & sdr_flag, 0);
        assert_eq!(encoder.support.flags() & hdr_flag, 0);
        let base = SDP.replace("Format:0", &format!("Format:{codec}"));
        let hdr = "a=x-nv-general.useReliableUdp:13\r\na=x-nv-video[0].dynamicRangeMode:1\r\n";
        let chroma = "a=x-ss-video[0].chromaSamplingType:1\r\n";
        let negotiate = |offer: &str, selection| {
            Mode::negotiate(offer, None, None, selection, crate::stream_budget::DEFAULT_FEC_PERCENT)
        };
        assert!(negotiate(&format!("{base}{chroma}"), encoder).is_ok());
        assert!(negotiate(&format!("{base}{hdr}"), encoder).is_ok());
        let combined = format!("{base}{hdr}{chroma}");
        assert!(negotiate(&combined, encoder).is_err());
        probe.yuv444_10[codec] = true;
        let encoder = select(probe);
        assert_ne!(encoder.support.flags() & hdr_flag, 0);
        assert!(negotiate(&combined, encoder).is_ok());
    }
}

#[test]
fn configured_fec_percentage_drives_repair_and_live_link_budget() {
    let encoder = || Selection {
        backend: Backend::Nvenc,
        support: crate::codec_support::CodecSupport::AVC_ONLY,
    };
    let default = Mode::negotiate(
        SDP,
        None,
        None,
        encoder(),
        crate::stream_budget::DEFAULT_FEC_PERCENT,
    )
    .unwrap();
    assert_eq!(default.fec_percentage, 20);

    let configured = format!("{SDP}a=x-ml-video.configuredBitrateKbps:45000\r\n");
    for (percentage, expected_link) in [(80, 18_096), (81, 18_196), (255, 35_596)] {
        let mut mode = Mode::negotiate(SDP, None, None, encoder(), percentage).unwrap();
        assert_eq!(mode.fec_percentage, percentage);
        let layout = crate::video_fec::FrameLayout::new(
            10 * 1024,
            1024,
            mode.fec_percentage,
        )
            .expect("configured percentage is supported");
        assert_eq!(layout.percent, percentage);
        assert_eq!(
            layout.repair(10, 0),
            ((10 * mode.fec_percentage).div_ceil(100), mode.fec_percentage)
        );
        mode.set_bitrate(10_000);
        assert_eq!(mode.link_kbps, expected_link);

        let negotiated = Mode::negotiate(
            &configured,
            None,
            None,
            encoder(),
            percentage,
        )
        .unwrap();
        let expected = crate::announce::pl_announced_bitrate(45_000, percentage as i32, false, 2);
        assert_eq!(negotiated.bitrate_kbps, expected as u32);
    }

    for invalid in [0, 256] {
        assert!(Mode::negotiate(SDP, None, None, encoder(), invalid).is_err());
    }
}

#[test]
fn nvenc_main10_and_444_keep_ffmpeg_fallbacks_after_native_sources() {
    let wgc = DesktopSource::GraphicsCapture {
        index: 0,
        color: crate::colorspace::WgcMode::Sdr,
        monitor: 1,
    };
    let ddx = DesktopSource::Duplication {
        index: 0,
        scrgb: true,
        pq: true,
        monitor: 1,
    };
    let gdi = DesktopSource::Gdi {
        monitor: 1,
        name: [0u16; 32],
    };
    let native_wgc = DesktopSource::Native {
        method: "wgc-hdr",
        index: 0,
        monitor: 1,
    };
    let native_ddx = DesktopSource::Native {
        method: "scrgb-pq",
        index: 0,
        monitor: 1,
    };
    let ordered = order_capture_sources(
        &[&wgc, &ddx, &gdi],
        Backend::Nvenc,
        true,
        false,
        false,
        &native_wgc,
        &native_ddx,
    );
    assert_eq!(ordered.len(), 4);
    assert!(matches!(ordered[0], DesktopSource::Native { method: "wgc-hdr", .. }));
    assert!(matches!(ordered[1], DesktopSource::GraphicsCapture { .. }));
    assert!(matches!(ordered[2], DesktopSource::Native { method: "scrgb-pq", .. }));
    assert!(matches!(ordered[3], DesktopSource::Duplication { .. }));

    // QuickSync 4:2:0 prioritizes native zero-copy GPU capture ahead of raw FFmpeg fallback.
    let qsv_420 = order_capture_sources(
        &[&wgc, &ddx, &gdi],
        Backend::QuickSync,
        false,
        false,
        false,
        &native_wgc,
        &native_ddx,
    );
    assert!(matches!(qsv_420[0], DesktopSource::Native { method: "wgc-hdr", .. }));
    assert!(matches!(qsv_420[1], DesktopSource::GraphicsCapture { .. }));
    assert!(matches!(qsv_420[2], DesktopSource::Native { method: "scrgb-pq", .. }));
    assert!(matches!(qsv_420[3], DesktopSource::Duplication { .. }));

    // QuickSync 4:4:4 falls back to raw capture since native QSV is NV12/P010.
    let qsv_444 = order_capture_sources(
        &[&wgc, &ddx, &gdi],
        Backend::QuickSync,
        false,
        true,
        false,
        &native_wgc,
        &native_ddx,
    );
    assert!(qsv_444.iter().all(|s| !matches!(s, DesktopSource::Native { .. })));
}

#[test]
fn encrypted_video_sender_zeroes_reused_slab_headers_across_frames() {
    let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    server.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let dest = server.local_addr().unwrap();
    let client_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let key = [0x5Au8; 16];
    let now = Instant::now();
    let mut sender = Sender {
        source: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        timer: crate::network_send::Timer::open().unwrap(),
        next_frame_start: now,
        epoch: now,
        last_presentation: now,
        seq: 1,
        frame: 1,
        cipher: VideoCipher::new(&key).unwrap(),
        slab: Vec::new(),
        uso_supported: Some(false),
    };
    let selection = Selection {
        backend: Backend::Nvenc,
        support: crate::codec_support::CodecSupport::AVC_ONLY,
    };
    let mut mode = Mode::negotiate(
        SDP,
        None,
        None,
        selection,
        20,
    )
    .unwrap();
    mode.min_fec = 2;
    let frame1 = EncodedFrame {
        data: vec![0x33u8; 2048],
        pts: Some(Duration::ZERO),
        key: true,
        recovered: false,
        skipped_before: 0,
        native_index: None,
        rate_ack: None,
        target_update: None,
    };
    let frame2 = EncodedFrame {
        data: vec![0x44u8; 2048],
        pts: Some(Duration::from_millis(16)),
        key: false,
        recovered: false,
        skipped_before: 0,
        native_index: None,
        rate_ack: None,
        target_update: None,
    };
    sender.send(&client_sock, dest, &frame1, Some(now), mode).unwrap();
    sender.send(&client_sock, dest, &frame2, Some(now + Duration::from_millis(16)), mode).unwrap();

    let verifier = VideoCipher::new(&key).unwrap();
    let mut frame2_packets = 0usize;
    let mut buf = [0u8; 2048];
    while let Ok(n) = server.recv(&mut buf) {
        assert!(verifier.open(&mut buf[..n]), "AES-GCM decryption failed");
        let plain = &buf[32..n];
        let frame_idx = u32::from_le_bytes(plain[20..24].try_into().unwrap());
        if frame_idx == 2 {
            frame2_packets += 1;
            assert_eq!(plain[0], 0x90);
            assert_eq!(plain[1], 0, "RTP PT/Marker byte leaked stale ciphertext");
            assert_eq!(&plain[8..16], &[0u8; 8], "RTP SSRC/extension leaked stale ciphertext");
            assert_eq!(plain[25], 0, "NV_VIDEO_PACKET.reserved leaked stale ciphertext");
        }
        if frame2_packets >= 4 {
            break;
        }
    }
    assert!(frame2_packets >= 4);
}
