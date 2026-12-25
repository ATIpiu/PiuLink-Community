use crate::announce;
use crate::audio_sender;
use crate::keyboard;
use crate::media_crypto;
use crate::pointer_packet;
use crate::portable_video::{Codec, Packetizer as VideoPacketizer};
use crate::recovery::pl_audio_encode;
use crate::rtsp_record;
use crate::rtsp_request;
use crate::rtsp_setup_target::SetupChannel;
use crate::types::HostEvent;
use crate::HostState;
use anyhow::{ensure, Context, Result};
use rand::{rngs::OsRng, RngCore};
use rusty_enet::{
    EventNoRef, Host, HostSettings, Packet, PacketReceived, Socket, SocketOptions, MTU_MAX,
};
use std::collections::BTreeSet;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const MAX_RTSP_WORKERS: usize = 16;

struct WorkerSlot(Arc<AtomicUsize>);

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_worker(counter: &Arc<AtomicUsize>, limit: usize) -> Option<WorkerSlot> {
    let mut cur = counter.load(Ordering::Acquire);
    loop {
        if cur >= limit {
            return None;
        }
        match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(WorkerSlot(Arc::clone(counter))),
            Err(next) => cur = next,
        }
    }
}

const RECORD_HEADER: usize = 28;
const RECORD_MAX: usize = 65539;
const REPLAY_WINDOW: u32 = 1024;
const INPUT_DATA: u16 = 0x0206;
const REQUEST_IDR: u16 = 0x0302;
const PIULINK_EXT: u16 = 0x55a0;
const PIULINK_ACK: u16 = 0x55a1;

const AUDIO_DATAGRAM_BYTES: usize = 1400;
const AUDIO_RTP_BYTES: usize = 12;
const AUDIO_REPAIR_BYTES: usize = 24;
const AUDIO_CIPHER_BYTES: usize = (AUDIO_DATAGRAM_BYTES - AUDIO_REPAIR_BYTES) / 16 * 16;

const UTF8_TEXT_MAGIC: u32 = 0x17;

/// Computes exact Opus packet duration in milliseconds from RFC 6716 TOC byte,
/// falling back to `fallback_ms` when non-standard.
fn opus_packet_duration_ms(opus: &[u8], fallback_ms: u32) -> u32 {
    let Some(&toc) = opus.first() else {
        return fallback_ms;
    };
    let config = (toc >> 3) & 0x1f;
    let frame_us: u32 = match config {
        16 | 20 | 24 | 28 => 2_500,
        17 | 21 | 25 | 29 => 5_000,
        0 | 4 | 8 | 12 | 14 | 18 | 22 | 26 | 30 => 10_000,
        1 | 5 | 9 | 13 | 15 | 19 | 23 | 27 | 31 => 20_000,
        2 | 6 | 10 => 40_000,
        3 | 7 | 11 => 60_000,
        _ => return fallback_ms,
    };
    let frame_count: u32 = match toc & 0x03 {
        0 => 1,
        1 | 2 => 2,
        3 => opus.get(1).map(|&b| u32::from(b & 0x3f)).unwrap_or(1).max(1),
        _ => 1,
    };
    let total_ms = (frame_us * frame_count) / 1_000;
    if matches!(total_ms, 5 | 10 | 20 | 40 | 60) {
        total_ms
    } else {
        fallback_ms
    }
}

/// Variable-length Opus packetizer with AES-128-CBC + 4+2 Reed-Solomon FEC.
pub(crate) struct AudioPacketizer {
    key: Zeroizing<[u8; 16]>,
    key_id: u32,
    milliseconds: u32,
    sequence: u16,
    timestamp: u32,
    shards: [[u8; AUDIO_CIPHER_BYTES]; 6],
    group_max_len: usize,
}

impl AudioPacketizer {
    pub(crate) fn new(key: [u8; 16], key_id: u32, milliseconds: u32) -> Result<Self> {
        ensure!(
            matches!(milliseconds, 5 | 10 | 20 | 40 | 60),
            "unsupported Opus packet duration"
        );
        Ok(Self {
            key: Zeroizing::new(key),
            key_id,
            milliseconds,
            sequence: 0,
            timestamp: 0,
            shards: [[0; AUDIO_CIPHER_BYTES]; 6],
            group_max_len: 0,
        })
    }

    pub(crate) fn packetize(&mut self, opus: &[u8]) -> Result<Vec<Vec<u8>>> {
        ensure!(
            !opus.is_empty() && opus.len() < AUDIO_CIPHER_BYTES,
            "Opus packet size out of range"
        );
        let slot = usize::from(self.sequence % 4);
        if slot == 0 {
            self.group_max_len = 0;
            for shard in &mut self.shards {
                shard.fill(0);
            }
        }
        let sequence = self.sequence;
        let timestamp = self.timestamp;
        let mut iv = [0u8; 16];
        audio_sender::pl_audio_iv(&mut iv, self.key_id, sequence);
        let shard = &mut self.shards[slot];
        let length = unsafe {
            media_crypto::pl_opus_crypt(
                self.key.as_ptr(),
                self.key.len(),
                iv.as_ptr(),
                true,
                opus.as_ptr(),
                opus.len(),
                shard.as_mut_ptr(),
                shard.len(),
            )
        };
        ensure!(length > 0, "Opus packet encryption failed");
        let length = length as usize;
        self.group_max_len = self.group_max_len.max(length);

        let pkt_ms = opus_packet_duration_ms(opus, self.milliseconds);
        let mut header = [0u8; AUDIO_RTP_BYTES];
        let repair = audio_sender::pl_audio_data(
            &mut header,
            &mut self.sequence,
            &mut self.timestamp,
            pkt_ms,
        );
        let mut data = Vec::with_capacity(AUDIO_RTP_BYTES + length);
        data.extend_from_slice(&header);
        data.extend_from_slice(&shard[..length]);
        let mut packets = vec![data];

        if repair {
            let fec_len = self.group_max_len;
            let pointers = self.shards.each_mut().map(|s| s.as_mut_ptr());
            ensure!(
                unsafe { pl_audio_encode(pointers.as_ptr(), fec_len as u32) } == 0,
                "audio FEC failed"
            );
            for index in 0..2u8 {
                let mut parity_hdr = [0u8; AUDIO_REPAIR_BYTES];
                audio_sender::pl_audio_parity(
                    &mut parity_hdr,
                    sequence,
                    timestamp,
                    pkt_ms,
                    index,
                );
                let mut packet = Vec::with_capacity(AUDIO_REPAIR_BYTES + fec_len);
                packet.extend_from_slice(&parity_hdr);
                packet.extend_from_slice(&self.shards[4 + usize::from(index)][..fec_len]);
                packets.push(packet);
            }
        }
        Ok(packets)
    }
}

struct ActiveSession {
    key: [u8; 16],
    key_id: u32,
    peer_ip: IpAddr,
    peer_name: String,
    ping_payload: String,
    ping_cookie: [u8; 16],
    connect_token: u32,
    session_id: String,
    described: bool,
    channels: u8,
    started: bool,
    offer: Option<announce::Offer>,
    last_rtsp_seq: Option<u32>,
    next_rtsp_reply: u32,
    video_peer: Option<SocketAddr>,
    audio_peer: Option<SocketAddr>,
    video_packetizer: Option<VideoPacketizer>,
    audio_packetizer: Option<AudioPacketizer>,
    last_video_rtp_ticks: Option<u64>,
    sent_first_keyframe: bool,
    last_idr_request: Option<Instant>,
    width: u32,
    height: u32,
    fps: u32,
}

impl ActiveSession {
    fn new(
        key: [u8; 16],
        key_id: u32,
        peer_ip: IpAddr,
        peer_name: String,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Self {
        let ping_payload = format!("{:016X}", OsRng.next_u64());
        let mut ping_cookie = [0u8; 16];
        ping_cookie.copy_from_slice(ping_payload.as_bytes());
        let connect_token = OsRng.next_u32();
        let session_id = format!("{:016X}", OsRng.next_u64());
        // Prepare default packetizers so push_video_access_unit / push_audio_opus work immediately
        // even before ANNOUNCE if needed, and reconfigure them on ANNOUNCE.
        let video_packetizer = VideoPacketizer::with_codec(&key, 1024, 20, 2, Codec::Avc).ok();
        let audio_packetizer = AudioPacketizer::new(key, key_id, 5).ok();
        Self {
            key,
            key_id,
            peer_ip,
            peer_name,
            ping_payload,
            ping_cookie,
            connect_token,
            session_id,
            described: false,
            channels: 0,
            started: false,
            offer: None,
            last_rtsp_seq: None,
            next_rtsp_reply: 1,
            video_peer: None,
            audio_peer: None,
            video_packetizer,
            audio_packetizer,
            last_video_rtp_ticks: None,
            sent_first_keyframe: false,
            last_idr_request: None,
            width,
            height,
            fps,
        }
    }
}

pub struct RtspStreamManager {
    video_udp: Arc<UdpSocket>,
    audio_udp: Arc<UdpSocket>,
    video_port: u16,
    audio_port: u16,
    control_port: u16,
    rtsp_port: u16,
    session: Mutex<Option<ActiveSession>>,
    control_reset: AtomicBool,
    active_bitrate_kbps: AtomicU32,
}

pub struct BoundRtspSockets {
    rtsp_listener: TcpListener,
    control_udp: UdpSocket,
}

impl RtspStreamManager {
    pub fn bind(base_port: u16) -> Result<(Arc<Self>, BoundRtspSockets)> {
        let rtsp_port = base_port + 21;
        let video_port = base_port + 9;
        let control_port = base_port + 10;
        let audio_port = base_port + 11;

        let rtsp_listener = bind_tcp_reusable(rtsp_port)?;
        rtsp_listener.set_nonblocking(true)?;

        let video_udp = Arc::new(bind_udp_reusable(video_port)?);
        video_udp.set_read_timeout(Some(Duration::from_millis(25)))?;

        let audio_udp = Arc::new(bind_udp_reusable(audio_port)?);
        audio_udp.set_read_timeout(Some(Duration::from_millis(25)))?;

        let control_udp = bind_udp_reusable(control_port)?;

        let manager = Arc::new(Self {
            video_udp,
            audio_udp,
            video_port,
            audio_port,
            control_port,
            rtsp_port,
            session: Mutex::new(None),
            control_reset: AtomicBool::new(false),
            active_bitrate_kbps: AtomicU32::new(8_000),
        });

        Ok((
            manager,
            BoundRtspSockets {
                rtsp_listener,
                control_udp,
            },
        ))
    }

    pub fn spawn_workers(
        self: &Arc<Self>,
        sockets: BoundRtspSockets,
        state: Arc<HostState>,
    ) -> Result<Vec<JoinHandle<()>>> {
        let BoundRtspSockets {
            rtsp_listener,
            control_udp,
        } = sockets;
        let manager = Arc::clone(self);

        let mut workers = Vec::with_capacity(4);

        // 1. RTSP TCP accept loop
        {
            let mgr = Arc::clone(&manager);
            let st = Arc::clone(&state);
            let active_workers = Arc::new(AtomicUsize::new(0));
            workers.push(
                thread::Builder::new()
                    .name("piulink-android-rtsp".into())
                    .spawn(move || {
                        while !st.stop.load(Ordering::Acquire) {
                            match rtsp_listener.accept() {
                                Ok((stream, _peer)) => {
                                    let Some(slot) =
                                        try_acquire_worker(&active_workers, MAX_RTSP_WORKERS)
                                    else {
                                        drop(stream);
                                        continue;
                                    };
                                    let m = Arc::clone(&mgr);
                                    let s = Arc::clone(&st);
                                    let _ = thread::Builder::new()
                                        .name("piulink-android-rtsp-conn".into())
                                        .spawn(move || {
                                            let _slot = slot;
                                            let _ = m.handle_rtsp_connection(stream, &s);
                                        });
                                }
                                Err(err) if err.kind() == ErrorKind::WouldBlock => {
                                    thread::sleep(Duration::from_millis(10));
                                }
                                Err(_) => {
                                    if st.stop.load(Ordering::Acquire) {
                                        break;
                                    }
                                    thread::sleep(Duration::from_millis(20));
                                }
                            }
                        }
                    })?,
            );
        }

        // 2. Video UDP ping listener
        {
            let mgr = Arc::clone(&manager);
            let st = Arc::clone(&state);
            workers.push(
                thread::Builder::new()
                    .name("piulink-android-video-ping".into())
                    .spawn(move || {
                        let mut buf = [0u8; 256];
                        while !st.stop.load(Ordering::Acquire) {
                            match mgr.video_udp.recv_from(&mut buf) {
                                Ok((len, from)) if len >= 16 => {
                                    let mut guard = mgr.session.lock().unwrap();
                                    if let Some(sess) = guard.as_mut() {
                                        if from.ip() == sess.peer_ip
                                            && &buf[..16] == sess.ping_cookie.as_slice()
                                        {
                                            let is_first = sess.video_peer != Some(from);
                                            sess.video_peer = Some(from);
                                            if is_first {
                                                st.push_event(HostEvent::RequestIdr);
                                            }
                                        } else {
                                            *st.last_error.lock().unwrap() = Some(format!(
                                                "video_ping_mismatch len={len} from={from}"
                                            ));
                                        }
                                    }
                                }
                                Ok(_) => {}
                                Err(err)
                                    if matches!(
                                        err.kind(),
                                        ErrorKind::WouldBlock
                                            | ErrorKind::TimedOut
                                            | ErrorKind::Interrupted
                                    ) => {}
                                Err(_) => {
                                    if st.stop.load(Ordering::Acquire) {
                                        break;
                                    }
                                    thread::sleep(Duration::from_millis(10));
                                }
                            }
                        }
                    })?,
            );
        }

        // 3. Audio UDP ping listener
        {
            let mgr = Arc::clone(&manager);
            let st = Arc::clone(&state);
            workers.push(
                thread::Builder::new()
                    .name("piulink-android-audio-ping".into())
                    .spawn(move || {
                        let mut buf = [0u8; 256];
                        while !st.stop.load(Ordering::Acquire) {
                            match mgr.audio_udp.recv_from(&mut buf) {
                                Ok((len, from)) if len >= 16 => {
                                    let mut guard = mgr.session.lock().unwrap();
                                    if let Some(sess) = guard.as_mut() {
                                        if from.ip() == sess.peer_ip
                                            && &buf[..16] == sess.ping_cookie.as_slice()
                                        {
                                            sess.audio_peer = Some(from);
                                        }
                                    }
                                }
                                Ok(_) => {}
                                Err(err)
                                    if matches!(
                                        err.kind(),
                                        ErrorKind::WouldBlock
                                            | ErrorKind::TimedOut
                                            | ErrorKind::Interrupted
                                    ) => {}
                                Err(_) => {
                                    if st.stop.load(Ordering::Acquire) {
                                        break;
                                    }
                                    thread::sleep(Duration::from_millis(10));
                                }
                            }
                        }
                    })?,
            );
        }

        // 4. ENet Control server loop
        {
            let mgr = Arc::clone(&manager);
            let st = Arc::clone(&state);
            workers.push(
                thread::Builder::new()
                    .name("piulink-android-control".into())
                    .spawn(move || {
                        let _ = run_enet_control_loop(control_udp, mgr, st);
                    })?,
            );
        }

        Ok(workers)
    }

    pub fn rtsp_port(&self) -> u16 {
        self.rtsp_port
    }

    pub fn is_session_active(&self) -> bool {
        self.session.lock().unwrap().is_some()
    }

    pub fn prepare_session(
        &self,
        key: [u8; 16],
        key_id: u32,
        peer_ip: IpAddr,
        peer_name: String,
        width: u32,
        height: u32,
        fps: u32,
    ) {
        let mut guard = self.session.lock().unwrap();
        *guard = Some(ActiveSession::new(
            key, key_id, peer_ip, peer_name, width, height, fps,
        ));
        self.control_reset.store(true, Ordering::Release);
    }

    pub fn cancel_session(&self) -> bool {
        let mut guard = self.session.lock().unwrap();
        let existed = guard.take().is_some();
        if existed {
            self.control_reset.store(true, Ordering::Release);
        }
        existed
    }

    /// Packetizes and sends one Annex-B video access unit to the connected UDP video peer.
    pub fn push_video_access_unit(
        &self,
        annexb: &[u8],
        is_keyframe: bool,
        pts_us: u64,
        state: &HostState,
    ) -> bool {
        let (peer, packets) = {
            let mut guard = self.session.lock().unwrap();
            let Some(sess) = guard.as_mut() else {
                *state.last_error.lock().unwrap() = Some("push_video: no_session".into());
                return false;
            };
            let Some(peer) = sess.video_peer else {
                *state.last_error.lock().unwrap() = Some("push_video: no_video_peer".into());
                return false;
            };
            if !sess.sent_first_keyframe && !is_keyframe {
                let should_req = sess
                    .last_idr_request
                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(200));
                if should_req {
                    sess.last_idr_request = Some(Instant::now());
                    state.push_event(HostEvent::RequestIdr);
                }
                return false;
            }
            let Some(packetizer) = sess.video_packetizer.as_mut() else {
                *state.last_error.lock().unwrap() = Some("push_video: no_packetizer".into());
                return false;
            };

            let raw_ticks = ((u128::from(pts_us) * 90_000) / 1_000_000) as u64;
            let ticks = match sess.last_video_rtp_ticks {
                Some(prev) => raw_ticks.max(prev + 1),
                None => raw_ticks,
            };
            sess.last_video_rtp_ticks = Some(ticks);

            let packets = match packetizer.packetize(annexb, ticks as u32) {
                Ok(p) => p,
                Err(e) => {
                    *state.last_error.lock().unwrap() =
                        Some(format!("push_video: packetize_err: {e}"));
                    return false;
                }
            };
            (peer, packets)
        };
        for packet in &packets {
            if let Err(e) = self.video_udp.send_to(packet, peer) {
                *state.last_error.lock().unwrap() = Some(format!("push_video: send_to_err: {e}"));
                return false;
            }
        }
        if is_keyframe && !packets.is_empty() {
            if let Some(sess) = self.session.lock().unwrap().as_mut() {
                sess.sent_first_keyframe = true;
            }
        }
        state.video_frames_sent.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// Packetizes and sends one Opus audio frame to the connected UDP audio peer.
    pub fn push_audio_opus(&self, opus: &[u8], state: &HostState) -> bool {
        let (peer, packets) = {
            let mut guard = self.session.lock().unwrap();
            let Some(sess) = guard.as_mut() else {
                return false;
            };
            let Some(peer) = sess.audio_peer else {
                return false;
            };
            let Some(packetizer) = sess.audio_packetizer.as_mut() else {
                return false;
            };
            let Ok(packets) = packetizer.packetize(opus) else {
                return false;
            };
            (peer, packets)
        };
        for packet in &packets {
            if self.audio_udp.send_to(packet, peer).is_err() {
                return false;
            }
        }
        state.audio_frames_sent.fetch_add(1, Ordering::Relaxed);
        true
    }

    fn handle_rtsp_connection(&self, mut stream: TcpStream, state: &HostState) -> Result<()> {
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

        let key = {
            let guard = self.session.lock().unwrap();
            guard.as_ref().context("no active RTSP session")?.key
        };

        // Require encrypted RTSP (`rtspenc://`) whenever a session key is active.
        let mut peek = [0u8; 4];
        match stream.peek(&mut peek) {
            Ok(n) if n >= 4 => {}
            _ => return Ok(()),
        }
        if rtsp_record::encrypted_payload_length(peek).is_none() {
            let _ = stream.shutdown(Shutdown::Both);
            return Ok(());
        }

        loop {
            if state.stop.load(Ordering::Acquire) {
                break;
            }
            let mut hdr = [0u8; rtsp_record::HEADER];
            match stream.read_exact(&mut hdr) {
                Ok(()) => {}
                Err(err)
                    if matches!(
                        err.kind(),
                        ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset
                    ) =>
                {
                    return Ok(());
                }
                Err(err) => return Err(err.into()),
            }
            let (seq, request_text) = rtsp_request::decode(hdr, &key, |dst| {
                stream.read_exact(dst)?;
                Ok(())
            })?;
            let seq_opt = Some(seq);

            let method = request_text.split_whitespace().next().unwrap_or("");
            let is_play = method == "PLAY";
            let is_teardown = method == "TEARDOWN";
            let client_close = request_text
                .lines()
                .any(|l| l.eq_ignore_ascii_case("Connection: close"));

            let (outgoing_seq, reply, event_to_emit) =
                self.process_rtsp_request(seq_opt, &request_text)?;

            if let Some(ev) = event_to_emit {
                state.push_event(ev);
            }

            let mut record = vec![0u8; rtsp_record::HEADER];
            record.extend_from_slice(reply.as_bytes());
            ensure!(
                rtsp_record::seal(&key, true, outgoing_seq, &mut record),
                "RTSP seal failed"
            );
            stream.write_all(&record)?;
            stream.flush()?;

            if is_play || is_teardown || client_close || reply.starts_with("RTSP/1.0 500 ") {
                break;
            }
        }
        let _ = stream.shutdown(Shutdown::Write);
        Ok(())
    }

    fn process_rtsp_request(
        &self,
        seq_opt: Option<u32>,
        text: &str,
    ) -> Result<(u32, String, Option<HostEvent>)> {
        let mut guard = self.session.lock().unwrap();
        let sess = guard.as_mut().context("no active RTSP session")?;

        if let Some(seq) = seq_opt {
            ensure!(
                sess.last_rtsp_seq.is_none_or(|last| seq > last),
                "stale RTSP request sequence"
            );
            sess.last_rtsp_seq = Some(seq);
        }
        let reply_seq = sess.next_rtsp_reply;
        sess.next_rtsp_reply = reply_seq.checked_add(1).context("RTSP sequence overflow")?;

        let (headers, body) = text
            .split_once("\r\n\r\n")
            .or_else(|| text.split_once("\n\n"))
            .context("missing RTSP header terminator")?;
        let mut lines = headers.lines();
        let mut req_line = lines
            .next()
            .context("missing RTSP request line")?
            .split_ascii_whitespace();
        let method = req_line.next().context("missing RTSP method")?;
        let target = req_line.next().context("missing RTSP target")?;
        ensure!(
            req_line.next() == Some("RTSP/1.0") && req_line.next().is_none(),
            "invalid RTSP request line"
        );

        let mut cseq = None;
        for header in lines {
            if let Some((k, v)) = header.split_once(':') {
                if k.eq_ignore_ascii_case("CSeq") {
                    cseq = Some(v.trim().parse::<u32>()?);
                } else if k.eq_ignore_ascii_case("Session") {
                    let s = v.trim().split(';').next().unwrap_or("");
                    ensure!(s == sess.session_id, "wrong RTSP session");
                }
            }
        }
        let cseq = cseq.context("missing RTSP CSeq")?;

        let mut extra = String::new();
        let mut response_body = String::new();
        let mut emit_event = None;

        let status = match method {
            "OPTIONS" => 200,
            "DESCRIBE" => {
                sess.described = true;
                response_body.push_str(
                    "a=x-ss-general.featureFlags:0\n\
                     a=x-ss-general.encryptionSupported:7\n\
                     a=x-ss-general.encryptionRequested:7\n\
                     sprop-parameter-sets=AAAAAU\n",
                );
                extra.push_str("Content-Type: application/sdp\r\n");
                200
            }
            "SETUP" if sess.described && !sess.started => {
                let channel = match SetupChannel::from_target(target.as_bytes()) {
                    Some(SetupChannel::Video) => Some((
                        2u8,
                        self.video_port,
                        format!("X-SS-Ping-Payload: {}", sess.ping_payload),
                    )),
                    Some(SetupChannel::Audio) => Some((
                        1u8,
                        self.audio_port,
                        format!("X-SS-Ping-Payload: {}", sess.ping_payload),
                    )),
                    Some(SetupChannel::Control) => Some((
                        4u8,
                        self.control_port,
                        format!("X-SS-Connect-Data: {}", sess.connect_token),
                    )),
                    None => None,
                };
                if let Some((bit, port, info)) = channel {
                    sess.channels |= bit;
                    extra = format!(
                        "Session: {};timeout = 90\r\nTransport: server_port={port}\r\n{info}\r\n",
                        sess.session_id
                    );
                    200
                } else {
                    404
                }
            }
            "ANNOUNCE" if sess.channels == 7 && !sess.started => {
                let parsed = announce::parse(body.as_bytes()).filter(|o| {
                    matches!(o.codec, 0 | 1)
                        && matches!(o.channels, 2 | 6 | 8)
                        && matches!(o.packet_duration, 5 | 10 | 20)
                        && (256..=1472).contains(&o.packet_size)
                        && (0..=255).contains(&o.fec_min)
                        && (64..=8192).contains(&o.width)
                        && (64..=8192).contains(&o.height)
                        && o.width % 2 == 0
                        && o.height % 2 == 0
                        && (1..=360).contains(&o.fps)
                        && (1..=500_000).contains(&o.bitrate)
                });
                if let Some(offer) = parsed {
                    let codec = if offer.codec == 1 {
                        Codec::Hevc
                    } else {
                        Codec::Avc
                    };
                    sess.video_packetizer = Some(VideoPacketizer::with_codec(
                        &sess.key,
                        offer.packet_size as usize,
                        20,
                        offer.fec_min as u32,
                        codec,
                    )?);
                    sess.audio_packetizer = Some(AudioPacketizer::new(
                        sess.key,
                        sess.key_id,
                        offer.packet_duration as u32,
                    )?);
                    sess.width = offer.width as u32;
                    sess.height = offer.height as u32;
                    sess.fps = offer.fps as u32;
                    self.active_bitrate_kbps
                        .store((offer.bitrate as u32).clamp(500, 150_000), Ordering::Release);
                    sess.offer = Some(offer);
                    200
                } else {
                    461
                }
            }
            "PLAY" if sess.offer.is_some() && !sess.started => {
                sess.started = true;
                let offer = sess.offer.unwrap();
                emit_event = Some(HostEvent::StartCapture {
                    width: offer.width as u32,
                    height: offer.height as u32,
                    fps: offer.fps as u32,
                    bitrate_kbps: offer.bitrate as u32,
                    codec: if offer.codec == 1 {
                        "hevc".to_owned()
                    } else {
                        "h264".to_owned()
                    },
                });
                200
            }
            "TEARDOWN" => {
                drop(guard.take());
                self.control_reset.store(true, Ordering::Release);
                emit_event = Some(HostEvent::StopCapture);
                200
            }
            "SETUP" | "ANNOUNCE" | "PLAY" => 455,
            _ => 404,
        };

        extra.push_str(&format!("Content-Length: {}\r\n", response_body.len()));
        let reason = match status {
            200 => "OK",
            404 => "NOT FOUND",
            455 => "METHOD NOT VALID IN THIS STATE",
            461 => "UNSUPPORTED TRANSPORT",
            _ => "INTERNAL SERVER ERROR",
        };
        let reply = format!(
            "RTSP/1.0 {status} {reason}\r\nCSeq: {cseq}\r\n{extra}\r\n{response_body}"
        );
        Ok((reply_seq, reply, emit_event))
    }
}

struct ControlUdpSocket(UdpSocket);

impl Socket for ControlUdpSocket {
    type Address = SocketAddr;
    type Error = io::Error;

    fn init(&mut self, _: SocketOptions) -> io::Result<()> {
        self.0.set_nonblocking(true)
    }

    fn send(&mut self, peer: SocketAddr, packet: &[u8]) -> io::Result<usize> {
        match self.0.send_to(packet, peer) {
            Ok(n) => Ok(n),
            Err(err) if is_transient_udp_err(&err) => Ok(0),
            Err(err) => Err(err),
        }
    }

    fn receive(
        &mut self,
        buffer: &mut [u8; MTU_MAX],
    ) -> io::Result<Option<(SocketAddr, PacketReceived)>> {
        let mut datagram = [0u8; MTU_MAX + 1];
        for _ in 0..16 {
            match self.0.recv_from(&mut datagram) {
                Ok((size, peer)) if size <= MTU_MAX => {
                    buffer[..size].copy_from_slice(&datagram[..size]);
                    return Ok(Some((peer, PacketReceived::Complete(size))));
                }
                Ok(_) => {}
                Err(err) if is_transient_udp_err(&err) => return Ok(None),
                Err(err) => return Err(err),
            }
        }
        Ok(None)
    }
}

fn is_transient_udp_err(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        ErrorKind::WouldBlock
            | ErrorKind::TimedOut
            | ErrorKind::Interrupted
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionRefused
            | ErrorKind::ConnectionAborted
            | ErrorKind::NetworkDown
            | ErrorKind::NetworkUnreachable
            | ErrorKind::HostUnreachable
    )
}

#[derive(Default)]
struct Sequences {
    newest: u32,
    seen: BTreeSet<u32>,
}

impl Sequences {
    fn accept(&mut self, sequence: u32) -> bool {
        if self.newest.saturating_sub(sequence) >= REPLAY_WINDOW {
            return false;
        }
        if sequence > self.newest {
            self.newest = sequence;
            let first = sequence.saturating_sub(REPLAY_WINDOW - 1);
            while self.seen.first().is_some_and(|v| *v < first) {
                self.seen.pop_first();
            }
        }
        self.seen.insert(sequence)
    }
}

fn authenticate_control<'a>(
    key: &[u8; 16],
    record: &'a mut [u8],
    received: &mut Sequences,
) -> Option<(u32, u16, &'a [u8])> {
    if !(RECORD_HEADER..=RECORD_MAX).contains(&record.len())
        || !media_crypto::control_packet(key, true, false, false, 0, record)
    {
        return None;
    }
    let sequence = u32::from_le_bytes(record[4..8].try_into().ok()?);
    if !received.accept(sequence) {
        return None;
    }
    let kind = u16::from_le_bytes(record[24..26].try_into().ok()?);
    Some((sequence, kind, &record[RECORD_HEADER..]))
}

fn piulink_ack_record(
    key: &[u8; 16],
    sequence: u32,
    operation: u32,
    value: u32,
) -> Option<[u8; RECORD_HEADER + 8]> {
    let mut record = [0u8; RECORD_HEADER + 8];
    record[24..26].copy_from_slice(&PIULINK_ACK.to_le_bytes());
    record[26..28].copy_from_slice(&8u16.to_le_bytes());
    record[28..32].copy_from_slice(&operation.to_le_bytes());
    record[32..36].copy_from_slice(&value.to_le_bytes());
    media_crypto::control_packet(key, true, true, true, sequence, &mut record).then_some(record)
}

/// Parses an inner Moonlight `INPUT_DATA` payload (`[len: u32 BE][kind: u32 LE][payload...]`)
/// into a `HostEvent`.
pub fn parse_input_packet(body: &[u8], scroll_acc: &mut i32) -> Option<HostEvent> {
    if body.len() < 8 {
        return None;
    }
    let declared_len = u32::from_be_bytes(body[..4].try_into().ok()?) as usize;
    if declared_len != body.len() - 4 {
        return None;
    }
    let kind = u32::from_le_bytes(body[4..8].try_into().ok()?);
    let word = |i: usize| i16::from_be_bytes([body[i], body[i + 1]]);
    match (kind, body.len()) {
        (3 | 4, 14) => {
            let mut key = keyboard::Key {
                code: 0,
                release: false,
                flags: 0,
                modifiers: 0,
            };
            if !keyboard::pl_read_key(body.try_into().ok()?, &mut key) {
                return None;
            }
            Some(HostEvent::InputKey {
                vk_code: u16::from(key.code),
                down: !key.release,
                modifiers: key.modifiers,
            })
        }
        (5, 18) if word(14) > 0 && word(16) > 0 => Some(HostEvent::InputMouseAbs {
            x: word(8),
            y: word(10),
            ref_w: word(14),
            ref_h: word(16),
        }),
        (7, 12) => Some(HostEvent::InputMouseRel {
            dx: word(8),
            dy: word(10),
        }),
        (8 | 9, 9) if (1..=5).contains(&body[8]) => Some(HostEvent::InputMouseButton {
            down: kind == 8,
            button: body[8],
        }),
        (10, 14) => {
            *scroll_acc += i32::from(word(8));
            let clicks = *scroll_acc / 120;
            *scroll_acc %= 120;
            if clicks != 0 {
                Some(HostEvent::InputMouseScroll {
                    clicks: clicks as i16,
                })
            } else {
                None
            }
        }
        (UTF8_TEXT_MAGIC, len) if len > 8 => {
            let text = std::str::from_utf8(&body[8..]).ok()?;
            if text.is_empty() {
                return None;
            }
            Some(HostEvent::InputText {
                text: text.to_owned(),
            })
        }
        (pointer_packet::TOUCH, 36) => {
            let pkt = pointer_packet::Packet::decode(body)?;
            if let pointer_packet::Tool::Touch { id, .. } = pkt.tool {
                Some(HostEvent::InputTouch {
                    pointer_id: id,
                    event_type: body[8],
                    x: pkt.point[0],
                    y: pkt.point[1],
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

fn run_enet_control_loop(
    socket: UdpSocket,
    manager: Arc<RtspStreamManager>,
    state: Arc<HostState>,
) -> io::Result<()> {
    let settings = HostSettings {
        peer_limit: 4,
        ..HostSettings::default()
    };
    let mut host = Host::new(ControlUdpSocket(socket), settings)
        .map_err(|e| io::Error::other(format!("ENet control init: {e}")))?;
    host.set_maximum_packet_size(RECORD_MAX)
        .map_err(io::Error::other)?;
    host.set_maximum_waiting_data(4 * RECORD_MAX)
        .map_err(io::Error::other)?;

    let mut selected: Option<(rusty_enet::PeerID, Instant)> = None;
    let mut authenticated_peer = false;
    let mut received = Sequences::default();
    let mut server_sequence = 0u32;
    let mut scroll_acc = 0i32;

    while !state.stop.load(Ordering::Acquire) {
        if manager.control_reset.swap(false, Ordering::AcqRel) {
            if let Some((peer, _)) = selected.take() {
                host.peer_mut(peer).disconnect_now(0);
            }
            if authenticated_peer {
                authenticated_peer = false;
                state.push_event(HostEvent::PeerDisconnected);
            }
            received = Sequences::default();
            server_sequence = 0;
            scroll_acc = 0;
        }

        let session_meta = {
            let guard = manager.session.lock().unwrap();
            guard
                .as_ref()
                .map(|s| (s.key, s.connect_token, s.peer_name.clone(), s.peer_ip))
        };

        let event = match host.service() {
            Ok(ev) => ev.map(|e| e.no_ref()),
            Err(err) if is_transient_udp_err(&err) => {
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(5));
                continue;
            }
        };

        match event {
            Some(EventNoRef::Connect { peer, data }) => {
                if let Some((_, token, _, _)) = &session_meta {
                    if selected.is_none() && data == *token {
                        host.peer_mut(peer).set_timeout(32, 15_000, 30_000);
                        selected = Some((peer, Instant::now() + Duration::from_secs(5)));
                    } else {
                        host.peer_mut(peer).disconnect_now(0);
                    }
                } else {
                    host.peer_mut(peer).disconnect_now(0);
                }
            }
            Some(EventNoRef::Disconnect { peer, .. })
                if selected.is_some_and(|(p, _)| p == peer) =>
            {
                selected = None;
                if authenticated_peer {
                    authenticated_peer = false;
                    state.push_event(HostEvent::PeerDisconnected);
                }
            }
            Some(EventNoRef::Receive { peer, packet, .. })
                if selected.is_some_and(|(p, _)| p == peer) =>
            {
                let Some((key, _, peer_name, _)) = &session_meta else {
                    continue;
                };
                let mut record = packet.data().to_vec();
                if let Some((_seq, kind, body)) = authenticate_control(key, &mut record, &mut received)
                {
                    if !authenticated_peer {
                        authenticated_peer = true;
                        state.push_event(HostEvent::PeerConnected {
                            name: peer_name.clone(),
                        });
                    }
                    match kind {
                        REQUEST_IDR => {
                            state.push_event(HostEvent::RequestIdr);
                        }
                        INPUT_DATA => {
                            if let Some(ev) = parse_input_packet(body, &mut scroll_acc) {
                                state.input_events_received.fetch_add(1, Ordering::Relaxed);
                                state.push_event(ev);
                            }
                        }
                        PIULINK_EXT if body.len() == 8 => {
                            let op = u32::from_le_bytes(body[..4].try_into().unwrap());
                            let val = u32::from_le_bytes(body[4..8].try_into().unwrap());
                            let ack_opt = match (op, val) {
                                (0, _) => Some(4),
                                (1, target_kbps) => {
                                    let clamped = target_kbps.clamp(500, 150_000);
                                    manager.active_bitrate_kbps.store(clamped, Ordering::Release);
                                    state.push_event(HostEvent::UpdateBitrate {
                                        bitrate_kbps: clamped,
                                    });
                                    Some(clamped)
                                }
                                (2, 2) => {
                                    Some(manager.active_bitrate_kbps.load(Ordering::Acquire).max(500))
                                }
                                (2 | 4, 0 | 1) => Some(if val == 1 { 1 } else { 2 }),
                                (3, _) | (6 | 7, 0 | 1) => Some(0),
                                _ => None,
                            };
                            if let Some(ack_val) = ack_opt {
                                let seq = server_sequence;
                                server_sequence = server_sequence.wrapping_add(1);
                                if let Some(ack) = piulink_ack_record(key, seq, op, ack_val) {
                                    let _ = host.peer_mut(peer).send(0, &Packet::reliable(&ack[..]));
                                    host.flush();
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            None => thread::sleep(Duration::from_millis(2)),
            _ => {}
        }
    }

    if let Some((peer, _)) = selected {
        host.peer_mut(peer).disconnect_now(0);
    }
    Ok(())
}

pub(crate) fn bind_tcp_reusable(port: u16) -> io::Result<TcpListener> {
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )?;
    let _ = socket.set_reuse_address(true);
    socket.bind(&addr.into())?;
    socket.listen(64)?;
    Ok(socket.into())
}

pub(crate) fn bind_udp_reusable(port: u16) -> io::Result<UdpSocket> {
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )?;
    let _ = socket.set_reuse_address(true);
    socket.bind(&addr.into())?;
    Ok(socket.into())
}
