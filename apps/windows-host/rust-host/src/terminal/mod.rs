//! Zero-config persistent Remote Terminal (`piulink-terminal-v1`) for pure-Rust Windows Host.

pub mod cli_commands;
pub mod conpty;
pub mod manager;
pub mod pipe;
pub mod protocol;

pub use cli_commands::{run_terminal_attach, run_terminal_helper};
pub use manager::{default_history_directory, handle_terminal_http, RemoteTerminalManager};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::protocol::{
        decode_exit_payload, decode_pid_payload, decode_resize_payload, encode_exit_payload,
        encode_frame, encode_pid_payload, encode_resize_payload, extract_preview, read_frame,
        write_frame, CreateTerminalSessionRequest, IncrementalFrameReader, PollFrame,
        TerminalRingBuffer, TerminalSessionInfo, TerminalSessionsResponse,
        TerminalTranscriptResponse, Utf8ChunkStitcher, FRAME_EXIT, FRAME_INPUT, FRAME_META,
        FRAME_OUTPUT, FRAME_PING, FRAME_PONG, FRAME_RESIZE, MAX_FRAME_PAYLOAD_BYTES,
        UPGRADE_PROTOCOL,
    };
    use base64::Engine as _;
    use piulink_host_core::companion::{TerminalHttpRequest, TerminalHttpStream};
    use std::collections::HashMap;
    use std::io::{Cursor, ErrorKind, Read, Write};
    use std::time::{Duration, Instant};

    struct MemHttpStream {
        read_data: Cursor<Vec<u8>>,
        written: Vec<u8>,
    }

    impl MemHttpStream {
        fn new() -> Self {
            Self {
                read_data: Cursor::new(Vec::new()),
                written: Vec::new(),
            }
        }
    }

    impl Read for MemHttpStream {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.read_data.read(buf)
        }
    }

    impl Write for MemHttpStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl TerminalHttpStream for MemHttpStream {
        fn set_terminal_streaming_mode(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct DuplexChannelStream {
        rx: std::sync::mpsc::Receiver<Vec<u8>>,
        tx: std::sync::mpsc::Sender<Vec<u8>>,
        pending: Vec<u8>,
        read_timeout: Option<Duration>,
    }

    impl DuplexChannelStream {
        fn pair() -> (Self, Self) {
            let (tx_a, rx_b) = std::sync::mpsc::channel();
            let (tx_b, rx_a) = std::sync::mpsc::channel();
            (
                Self {
                    rx: rx_a,
                    tx: tx_a,
                    pending: Vec::new(),
                    read_timeout: Some(Duration::from_secs(5)),
                },
                Self {
                    rx: rx_b,
                    tx: tx_b,
                    pending: Vec::new(),
                    read_timeout: Some(Duration::from_secs(5)),
                },
            )
        }
    }

    impl Read for DuplexChannelStream {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if !self.pending.is_empty() {
                let n = buf.len().min(self.pending.len());
                buf[..n].copy_from_slice(&self.pending[..n]);
                self.pending.drain(..n);
                return Ok(n);
            }
            let chunk = match self.read_timeout {
                Some(t) => match self.rx.recv_timeout(t) {
                    Ok(c) => c,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        return Err(std::io::Error::new(ErrorKind::TimedOut, "timeout"));
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Ok(0),
                },
                None => match self.rx.recv() {
                    Ok(c) => c,
                    Err(_) => return Ok(0),
                },
            };
            if chunk.is_empty() {
                return Ok(0);
            }
            let n = buf.len().min(chunk.len());
            buf[..n].copy_from_slice(&chunk[..n]);
            if n < chunk.len() {
                self.pending.extend_from_slice(&chunk[n..]);
            }
            Ok(n)
        }
    }

    impl Write for DuplexChannelStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            self.tx
                .send(buf.to_vec())
                .map_err(|_| std::io::Error::new(ErrorKind::BrokenPipe, "closed"))?;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl TerminalHttpStream for DuplexChannelStream {
        fn set_terminal_streaming_mode(&mut self) -> std::io::Result<()> {
            self.read_timeout = Some(Duration::from_millis(15));
            Ok(())
        }
    }

    #[test]
    fn framing_and_payload_roundtrip() {
        let mut wire = Vec::new();
        write_frame(&mut wire, FRAME_OUTPUT, b"hello world").unwrap();
        write_frame(&mut wire, FRAME_RESIZE, &encode_resize_payload(132, 43)).unwrap();
        write_frame(&mut wire, FRAME_EXIT, &encode_exit_payload(-42)).unwrap();
        write_frame(&mut wire, FRAME_PING, &[]).unwrap();

        let mut cursor = Cursor::new(wire);
        let f1 = read_frame(&mut cursor, MAX_FRAME_PAYLOAD_BYTES)
            .unwrap()
            .unwrap();
        assert_eq!(f1.frame_type, FRAME_OUTPUT);
        assert_eq!(f1.payload, b"hello world");

        let f2 = read_frame(&mut cursor, MAX_FRAME_PAYLOAD_BYTES)
            .unwrap()
            .unwrap();
        assert_eq!(f2.frame_type, FRAME_RESIZE);
        assert_eq!(decode_resize_payload(&f2.payload), Some((132, 43)));

        let f3 = read_frame(&mut cursor, MAX_FRAME_PAYLOAD_BYTES)
            .unwrap()
            .unwrap();
        assert_eq!(f3.frame_type, FRAME_EXIT);
        assert_eq!(decode_exit_payload(&f3.payload), Some(-42));

        let f4 = read_frame(&mut cursor, MAX_FRAME_PAYLOAD_BYTES)
            .unwrap()
            .unwrap();
        assert_eq!(f4.frame_type, FRAME_PING);
        assert!(f4.payload.is_empty());

        assert!(read_frame(&mut cursor, MAX_FRAME_PAYLOAD_BYTES)
            .unwrap()
            .is_none());

        assert_eq!(decode_pid_payload(&encode_pid_payload(9876)), Some(9876));
        assert_eq!(decode_resize_payload(&[0, 0, 0, 24]), None);
        assert_eq!(decode_resize_payload(&[0xFF, 0xFF, 0, 24]), None);
    }

    #[test]
    fn incremental_frame_reader_handles_partial_and_pipelined() {
        let frame_a = encode_frame(FRAME_INPUT, b"abc");
        let frame_b = encode_frame(FRAME_PONG, &[]);
        let mut combined = Vec::new();
        combined.extend_from_slice(&frame_a);
        combined.extend_from_slice(&frame_b);

        // Pre-buffer first 4 bytes (incomplete header), stream the rest.
        let mut reader = IncrementalFrameReader::new(combined[..4].to_vec(), 1024);
        assert!(reader.try_pop_buffered().unwrap().is_none());

        let mut rest = Cursor::new(combined[4..].to_vec());
        match reader.poll_read(&mut rest).unwrap() {
            PollFrame::Frame(f) => {
                assert_eq!(f.frame_type, FRAME_INPUT);
                assert_eq!(f.payload, b"abc");
            }
            _ => panic!("expected FRAME_INPUT"),
        }
        match reader.poll_read(&mut rest).unwrap() {
            PollFrame::Frame(f) => {
                assert_eq!(f.frame_type, FRAME_PONG);
                assert!(f.payload.is_empty());
            }
            _ => panic!("expected FRAME_PONG"),
        }
    }

    #[test]
    fn ring_buffer_wraparound_and_tail() {
        let mut ring = TerminalRingBuffer::new(10);
        ring.append(b"123456");
        assert_eq!(ring.snapshot(None), b"123456");
        ring.append(b"7890abcd");
        assert_eq!(ring.snapshot(None), b"567890abcd");
        assert_eq!(ring.snapshot(Some(4)), b"abcd");
        ring.append(b"0123456789XYZ");
        assert_eq!(ring.snapshot(None), b"3456789XYZ");
    }

    #[test]
    fn ring_buffer_aligns_multibyte_utf8_and_partial_ansi_csi_on_wrap_and_tail() {
        // 16-byte ring buffer with 24-byte Chinese text "终端中文输出测试" (8 chars * 3 bytes):
        // raw 16-byte tail starts in the middle of a 3-byte codepoint; snapshot must trim
        // leading continuation bytes and return valid UTF-8 with zero U+FFFD!
        let mut ring = TerminalRingBuffer::new(16);
        ring.append("终端中文输出测试".as_bytes());
        let snap = ring.snapshot(None);
        let text = std::str::from_utf8(&snap).expect("snapshot must be valid UTF-8");
        assert_eq!(text, "文输出测试");

        // Tail slice landing inside a 4-byte emoji ("🚀" = 4 bytes) must also align cleanly.
        let mut emoji_ring = TerminalRingBuffer::new(32);
        emoji_ring.append("状态🚀正常".as_bytes());
        let tail = emoji_ring.snapshot(Some(8)); // cuts inside 🚀
        let tail_text = std::str::from_utf8(&tail).expect("tail snapshot must be valid UTF-8");
        assert_eq!(tail_text, "正常");

        // Partial ANSI CSI sequence split across wraparound (`\x1b[38;2;255;128;0m中文`)
        // must trim the orphan CSI parameter/final bytes instead of leaking `128;0m` garbage.
        let mut csi_ring = TerminalRingBuffer::new(14);
        csi_ring.append("\x1b[38;2;255;128;0m中文".as_bytes());
        let csi_snap = csi_ring.snapshot(None);
        assert_eq!(std::str::from_utf8(&csi_snap).unwrap(), "中文");
    }

    #[test]
    fn utf8_chunk_stitcher_reassembles_multibyte_chars_across_8kib_conpty_boundaries() {
        let mut payload = vec![b'a'; 8188];
        payload.extend_from_slice(b"\r\n"); // reaches byte 8190
        payload.extend_from_slice("中文状态正常\r\n".as_bytes()); // '中' straddles byte 8192 (2 bytes in chunk1, 1 byte in chunk2)
        let (chunk1, chunk2) = payload.split_at(8192);

        let mut stitcher = Utf8ChunkStitcher::new();
        let out1 = stitcher.push(chunk1);
        let out2 = stitcher.push(chunk2);
        assert!(stitcher.finish().is_empty());

        let s1 = std::str::from_utf8(&out1).expect("chunk1 output must be valid UTF-8");
        let s2 = std::str::from_utf8(&out2).expect("chunk2 output must be valid UTF-8");
        assert_eq!(s1.len(), 8190);
        assert_eq!(s2, "中文状态正常\r\n");

        let mut ring = TerminalRingBuffer::new(16 * 1024);
        ring.append(&out1);
        ring.append(&out2);
        let preview = extract_preview("", &ring.snapshot(Some(1024)));
        assert!(!preview.contains('\u{FFFD}'), "preview contained mojibake: {preview}");
        assert!(preview.ends_with("中文状态正常"), "got preview: {preview}");
    }

    #[test]
    fn preview_strips_ansi_and_picks_last_nonempty_line() {
        let chunk = b"\x1b[32mhello\x1b[0m\r\n\x1b]0;Window Title\x07\x1b[1;34mPS C:\\Users> echo ok\x1b[0m\r\n   \r\n";
        let preview = extract_preview("", chunk);
        assert_eq!(preview, "PS C:\\Users> echo ok");
    }

    #[test]
    fn json_schema_is_wire_compatible_camel_case() {
        let resp = TerminalSessionsResponse {
            protocol_version: 1,
            platform: "windows".to_string(),
            default_shell: "pwsh".to_string(),
            supports_admin: true,
            sessions: vec![TerminalSessionInfo {
                id: "abcdef123456".to_string(),
                short_id: "ABCDEF".to_string(),
                title: "PiuLink Terminal #ABCDEF".to_string(),
                shell: "cmd".to_string(),
                mode: "standard".to_string(),
                status: "live".to_string(),
                pid: Some(1234),
                cols: 120,
                rows: 32,
                created_at_utc: "2026-01-01T00:00:00Z".to_string(),
                last_active_at_utc: "2026-01-01T00:00:01Z".to_string(),
                exit_code: None,
                attached_clients: 1,
                local_window_open: false,
                preview: "C:\\>".to_string(),
            }],
        };
        let v = serde_json::to_value(&resp).unwrap();
        assert_eq!(v["protocolVersion"], 1);
        assert_eq!(v["platform"], "windows");
        assert_eq!(v["defaultShell"], "pwsh");
        assert_eq!(v["supportsAdmin"], true);
        let s = &v["sessions"][0];
        assert_eq!(s["shortId"], "ABCDEF");
        assert_eq!(s["pid"], 1234);
        assert!(s.get("exitCode").is_some());
        assert!(s["exitCode"].is_null());
        assert_eq!(s["attachedClients"], 1);
        assert_eq!(s["localWindowOpen"], false);

        let tr = TerminalTranscriptResponse {
            id: "abcdef123456".to_string(),
            short_id: "ABCDEF".to_string(),
            status: "exited".to_string(),
            mode: "standard".to_string(),
            exit_code: Some(0),
            transcript_base64: "aGk=".to_string(),
        };
        let tv = serde_json::to_value(&tr).unwrap();
        assert_eq!(tv["transcriptBase64"], "aGk=");
        assert_eq!(tv["exitCode"], 0);
    }

    #[cfg(windows)]
    #[test]
    fn real_conpty_echo_and_http_lifecycle() {
        let temp_dir = std::env::temp_dir().join(format!(
            "piulink-rust-host-term-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mgr = RemoteTerminalManager::new(temp_dir.clone(), false);

        // 1. GET /v1/terminal/sessions -> 200 empty
        let mut s = MemHttpStream::new();
        handle_terminal_http(
            &mgr,
            TerminalHttpRequest {
                method: "GET",
                raw_target: "/v1/terminal/sessions",
                headers: &HashMap::new(),
                body: Vec::new(),
                initial_stream_bytes: Vec::new(),
                peer_fingerprint: None,
            },
            &mut s,
        )
        .unwrap();
        let resp_str = String::from_utf8_lossy(&s.written);
        assert!(resp_str.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(resp_str.contains("\"protocolVersion\":1"));
        assert!(resp_str.contains("\"supportsAdmin\":true"));

        // 2. POST /v1/terminal/sessions -> 201 (cmd, openLocalWindow=false)
        let create_body = serde_json::to_vec(&CreateTerminalSessionRequest {
            mode: Some("standard".to_string()),
            shell: Some("cmd".to_string()),
            title: Some("RustHostTest".to_string()),
            cols: Some(100),
            rows: Some(30),
            open_local_window: Some(false),
        })
        .unwrap();
        let mut s2 = MemHttpStream::new();
        handle_terminal_http(
            &mgr,
            TerminalHttpRequest {
                method: "POST",
                raw_target: "/v1/terminal/sessions",
                headers: &HashMap::new(),
                body: create_body,
                initial_stream_bytes: Vec::new(),
                peer_fingerprint: None,
            },
            &mut s2,
        )
        .unwrap();
        let raw2 = String::from_utf8(s2.written).unwrap();
        assert!(raw2.starts_with("HTTP/1.1 201 Created\r\n"), "got: {raw2}");
        let body2 = raw2.split_once("\r\n\r\n").unwrap().1;
        let created: TerminalSessionInfo = serde_json::from_str(body2).unwrap();
        assert_eq!(created.shell, "cmd");
        assert_eq!(created.status, "live");
        assert!(created.pid.is_some());

        // 3. GET /v1/terminal/sessions/{id}/attach with Upgrade: piulink-terminal-v1
        let (mut server_side, mut client_side) = DuplexChannelStream::pair();
        let mgr_attach = mgr.clone();
        let session_id = created.id.clone();
        let attach_thread = std::thread::spawn(move || {
            let mut headers = HashMap::new();
            headers.insert("upgrade".to_string(), UPGRADE_PROTOCOL.to_string());
            headers.insert("connection".to_string(), "Upgrade".to_string());
            let target = format!("/v1/terminal/sessions/{session_id}/attach?cols=100&rows=30");
            handle_terminal_http(
                &mgr_attach,
                TerminalHttpRequest {
                    method: "GET",
                    raw_target: &target,
                    headers: &headers,
                    body: Vec::new(),
                    initial_stream_bytes: Vec::new(),
                    peer_fingerprint: None,
                },
                &mut server_side,
            )
        });

        // Read HTTP 101 response header from client_side.
        let mut header_buf = Vec::new();
        let mut byte = [0u8; 1];
        while !header_buf.ends_with(b"\r\n\r\n") {
            client_side.read_exact(&mut byte).unwrap();
            header_buf.push(byte[0]);
        }
        let header_text = String::from_utf8(header_buf).unwrap();
        assert!(
            header_text.starts_with("HTTP/1.1 101 Switching Protocols\r\n"),
            "got: {header_text}"
        );
        assert!(header_text.contains("Upgrade: piulink-terminal-v1"));

        // Send `echo RUST_HOST_TERM_OK` + `exit` over FRAME_INPUT.
        write_frame(
            &mut client_side,
            FRAME_INPUT,
            b"echo RUST_HOST_TERM_OK\r\nexit\r\n",
        )
        .unwrap();

        let mut saw_meta = false;
        let mut collected_output = Vec::new();
        let mut exit_code = None;
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            match read_frame(&mut client_side, MAX_FRAME_PAYLOAD_BYTES) {
                Ok(Some(frame)) => match frame.frame_type {
                    FRAME_META => saw_meta = true,
                    FRAME_OUTPUT => collected_output.extend_from_slice(&frame.payload),
                    FRAME_EXIT => {
                        exit_code = decode_exit_payload(&frame.payload);
                        break;
                    }
                    FRAME_PING => {
                        let _ = write_frame(&mut client_side, FRAME_PONG, &[]);
                    }
                    _ => {}
                },
                Ok(None) => break,
                Err(e) if e.kind() == ErrorKind::TimedOut => continue,
                Err(e) => panic!("read_frame error: {e}"),
            }
        }
        drop(client_side);
        let _ = attach_thread.join();

        let output_text = String::from_utf8_lossy(&collected_output);
        assert!(saw_meta, "expected initial FRAME_META");
        assert!(
            output_text.contains("RUST_HOST_TERM_OK"),
            "expected RUST_HOST_TERM_OK in ConPTY output, got: {output_text:?}"
        );
        assert_eq!(exit_code, Some(0), "expected clean cmd exit code 0");

        // 4. Verify transcript endpoint & persisted files on disk.
        let transcript = mgr.get_transcript(&created.id).expect("transcript exists");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&transcript.transcript_base64)
            .unwrap();
        assert!(String::from_utf8_lossy(&decoded).contains("RUST_HOST_TERM_OK"));
        assert!(temp_dir.join("sessions.json").is_file());
        assert!(temp_dir.join(format!("{}.log", created.id)).is_file());

        // 5. DELETE with removeHistory=true removes history + log file.
        let mut s_del = MemHttpStream::new();
        let del_target = format!("/v1/terminal/sessions/{}?removeHistory=true", created.id);
        handle_terminal_http(
            &mgr,
            TerminalHttpRequest {
                method: "DELETE",
                raw_target: &del_target,
                headers: &HashMap::new(),
                body: Vec::new(),
                initial_stream_bytes: Vec::new(),
                peer_fingerprint: None,
            },
            &mut s_del,
        )
        .unwrap();
        assert!(String::from_utf8_lossy(&s_del.written).starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(mgr.get_session_info(&created.id).is_none());
        assert!(!temp_dir.join(format!("{}.log", created.id)).exists());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn revoke_peer_sessions_immediately_disconnects_and_terminates_matching_pty_sessions() {
        let temp_dir = std::env::temp_dir().join(format!(
            "piulink-rust-host-term-revoke-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mgr = RemoteTerminalManager::new(temp_dir.clone(), false);

        let peer_a = "AAAA111122223333444455556666777788889999AAAABBBBCCCCDDDDEEEEFFFF";
        let peer_b = "BBBB111122223333444455556666777788889999AAAABBBBCCCCDDDDEEEEFFFF";

        let session_a = mgr
            .create_session_for_peer(
                CreateTerminalSessionRequest {
                    mode: Some("standard".to_string()),
                    shell: Some("cmd".to_string()),
                    title: Some("PeerA".to_string()),
                    cols: Some(80),
                    rows: Some(24),
                    open_local_window: Some(false),
                },
                Some(peer_a),
            )
            .unwrap();
        let session_b = mgr
            .create_session_for_peer(
                CreateTerminalSessionRequest {
                    mode: Some("standard".to_string()),
                    shell: Some("cmd".to_string()),
                    title: Some("PeerB".to_string()),
                    cols: Some(80),
                    rows: Some(24),
                    open_local_window: Some(false),
                },
                Some(peer_b),
            )
            .unwrap();

        let (mut server_a, mut client_a) = DuplexChannelStream::pair();
        let mgr_a = mgr.clone();
        let sid_a = session_a.id.clone();
        let attach_a = std::thread::spawn(move || {
            let mut headers = HashMap::new();
            headers.insert("upgrade".to_string(), UPGRADE_PROTOCOL.to_string());
            headers.insert("connection".to_string(), "Upgrade".to_string());
            let target = format!("/v1/terminal/sessions/{sid_a}/attach");
            handle_terminal_http(
                &mgr_a,
                TerminalHttpRequest {
                    method: "GET",
                    raw_target: &target,
                    headers: &headers,
                    body: Vec::new(),
                    initial_stream_bytes: Vec::new(),
                    peer_fingerprint: Some(peer_a),
                },
                &mut server_a,
            )
        });

        // Wait until the 101 Switching Protocols header is received on client_a.
        let mut header_buf = Vec::new();
        let mut byte = [0u8; 1];
        while !header_buf.ends_with(b"\r\n\r\n") {
            client_a.read_exact(&mut byte).unwrap();
            header_buf.push(byte[0]);
        }

        // Revoke peer_a only: session_a must terminate and attach_a must exit promptly,
        // while session_b stays live.
        let terminated_a = mgr.revoke_peer_sessions(Some(peer_a));
        assert_eq!(terminated_a, 1);

        let attach_res = attach_a.join().expect("attach thread panicked");
        assert!(attach_res.is_ok(), "attach loop returned error: {attach_res:?}");

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if mgr
                .get_session_info(&session_a.id)
                .is_some_and(|i| i.status == "exited")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(
            mgr.get_session_info(&session_a.id).unwrap().status,
            "exited"
        );
        assert_eq!(
            mgr.get_session_info(&session_b.id).unwrap().status,
            "live"
        );

        // Revoke all peers (password change): session_b must terminate too.
        let terminated_all = mgr.revoke_peer_sessions(None);
        assert_eq!(terminated_all, 1);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if mgr
                .get_session_info(&session_b.id)
                .is_some_and(|i| i.status == "exited")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(
            mgr.get_session_info(&session_b.id).unwrap().status,
            "exited"
        );

        drop(client_a);
        mgr.shutdown();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
