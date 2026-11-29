use crate::{
    video_cipher::VideoCipher,
    video_header::pl_write_header,
    video_sender::{pl_video_shard, pl_video_source},
};
use anyhow::{ensure, Context, Result};
use rusty_enet::{Event, Host, HostSettings};
use std::{
    io::{self, Read},
    net::{SocketAddr, UdpSocket},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub struct Mode {
    width: u32,
    height: u32,
    fps: u32,
    packet: usize,
    csc: u32,
    audio_ms: u32,
}
impl Mode {
    pub fn from_sdp(s: &str) -> Result<Self> {
        let field = |key: &str| -> Result<u32> {
            s.lines()
                .filter_map(|l| l.trim().strip_prefix("a=")?.split_once(':'))
                .find(|(k, _)| *k == key)
                .context("missing announced parameter")?
                .1
                .trim()
                .parse()
                .context("invalid announced value")
        };
        ensure!(
            field("x-nv-vqos[0].bitStreamFormat")? == 0,
            "only AVC is available"
        );
        ensure!(
            field("x-ss-general.encryptionEnabled")? & 7 == 7,
            "encrypted control, video and audio required"
        );
        ensure!(
            field("x-nv-audio.surround.numChannels")? == 2,
            "only stereo audio is available"
        );
        let m = Self {
            width: field("x-nv-video[0].clientViewportWd")?,
            height: field("x-nv-video[0].clientViewportHt")?,
            fps: field("x-nv-video[0].maxFPS")?,
            audio_ms: field("x-nv-aqos.packetDuration")?,
            csc: field("x-nv-video[0].encoderCscMode")?,
            packet: field("x-nv-video[0].packetSize")? as usize,
        };
        ensure!(
            (64..=3840).contains(&m.width)
                && (64..=2160).contains(&m.height)
                && matches!(m.audio_ms, 5 | 10)
                && m.csc <= 3
                && m.width % 2 == 0
                && m.height % 2 == 0
                && (1..=120).contains(&m.fps)
                && (256..=1472).contains(&m.packet),
            "unsupported video dimensions or packet size"
        );
        Ok(m)
    }
}

pub fn encoder_path() -> Result<PathBuf> {
    let path = PathBuf::from(
        std::env::var_os("PIULINK_FFMPEG")
            .context("set PIULINK_FFMPEG to the Windows FFmpeg executable")?,
    );
    ensure!(path.is_absolute() && path.is_file(), "invalid FFmpeg path");
    Ok(path)
}

struct Capture {
    child: Child,
    frames: mpsc::Receiver<Vec<u8>>,
}
impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Capture {
    fn start(m: Mode) -> Result<Self> {
        let executable = encoder_path()?;
        let range = if m.csc & 1 == 1 { "pc" } else { "tv" };
        let matrix = if m.csc >> 1 == 1 {
            "bt709"
        } else {
            "smpte170m"
        };
        let mut command = Command::new(executable);
        command
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                &format!("ddagrab=output_idx=0:framerate={}:output_fmt=bgra", m.fps),
                "-an",
                "-vf",
                &format!(
                    "hwdownload,format=bgra,scale={}:{}:flags=fast_bilinear:out_range={range}:out_color_matrix={matrix}",
                    m.width, m.height
                ),
                "-pix_fmt",
                "yuv420p",
                "-color_range", range, "-colorspace", matrix,
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
                "-b:v",
                "8000k",
                "-g",
                &m.fps.to_string(),
                "-x264-params",
                "aud=1:repeat-headers=1:scenecut=0",
                "-f",
                "h264",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command.spawn()?;
        let mut output = child.stdout.take().context("capture pipe unavailable")?;
        let (tx, frames) = mpsc::sync_channel(3);
        thread::spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 32768];
            let mut scan = 0;
            while let Ok(n) = output.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                while let Some(i) = buf[scan..]
                    .windows(5)
                    .position(|p| p[..4] == [0, 0, 0, 1] && p[4] & 31 == 9)
                {
                    let split = scan + i;
                    if split > 0 {
                        let tail = buf.split_off(split);
                        if tx.send(std::mem::replace(&mut buf, tail)).is_err() {
                            return;
                        }
                    }
                    scan = 5;
                }
                if buf.len() > 4 * 1024 * 1024 {
                    break;
                }
                scan = scan.max(buf.len().saturating_sub(4));
            }
        });
        Ok(Self { child, frames })
    }
}

struct Sender {
    seq: u32,
    frame: u32,
    cipher: VideoCipher,
}
impl Sender {
    fn send(&mut self, sock: &UdpSocket, to: SocketAddr, au: &[u8], m: Mode) -> Result<()> {
        let capacity = m.packet - 16;
        let mut header = [0; 8];
        let idr = au.windows(4).any(|p| p[..3] == [0, 0, 1] && p[3] & 31 == 5);
        ensure!(
            pl_write_header(&mut header, au.len(), capacity as u32, idr, false, 0),
            "invalid header"
        );
        let mut data = Vec::with_capacity(8 + au.len());
        data.extend_from_slice(&header);
        data.extend_from_slice(au);
        let packets = data.len().div_ceil(capacity);
        let blocks = packets.div_ceil(1023);
        ensure!(blocks <= 4, "encoded frame exceeds GameStream limit");
        let pts = ((self.frame as u64 - 1) * 90000 / u64::from(m.fps)) as u32;
        for (b, part) in data.chunks(1023 * capacity).enumerate() {
            let count = part.len().div_ceil(capacity) as u32;
            for (i, chunk) in part.chunks(capacity).enumerate() {
                let mut rtp = [0; 32];
                pl_video_source(
                    &mut rtp,
                    self.seq,
                    i as u32,
                    count,
                    self.frame,
                    b as u8,
                    (blocks - 1) as u8,
                );
                pl_video_shard(
                    &mut rtp,
                    self.seq,
                    i as u32,
                    pts,
                    self.frame,
                    count,
                    0,
                    b as u8,
                    (blocks - 1) as u8,
                );
                let mut packet = vec![0; 32 + 32 + capacity];
                packet[32..64].copy_from_slice(&rtp);
                packet[64..64 + chunk.len()].copy_from_slice(chunk);
                let (prefix, ciphertext) = packet.split_at_mut(32);
                ensure!(
                    self.cipher.seal(self.frame, prefix.try_into()?, ciphertext),
                    "video seal failed"
                );
                sock.send_to(&packet, to)?;
            }
            self.seq = self.seq.wrapping_add(count);
        }
        if self.frame == 1 {
            eprintln!(
                "Sent desktop frame 1: {}x{} AVC, {packets} encrypted packets",
                m.width, m.height
            );
        }
        self.frame = self
            .frame
            .checked_add(1)
            .context("frame counter exhausted")?;
        Ok(())
    }
}

pub fn stream(
    audio: UdpSocket,
    key_id: u32,
    control: UdpSocket,
    video: UdpSocket,
    connect: u32,
    ping: &[u8],
    key: &[u8; 16],
    mode: Mode,
    stop: &AtomicBool,
) -> Result<()> {
    video.set_nonblocking(true)?;
    let mut enet = Host::new(
        control,
        HostSettings {
            peer_limit: 2,
            ..Default::default()
        },
    )
    .map_err(|e| anyhow::anyhow!("ENet initialization: {e:?}"))?;
    let mut capture = None;
    let mut audio_socket = Some(audio);
    let mut sound = None;
    let mut peer_id = None;
    let mut input = crate::input::SessionInput::default();
    let mut dest = None;
    let mut last = Instant::now();
    let mut received_frame = Instant::now();
    let mut sender = Sender {
        seq: 0,
        frame: 1,
        cipher: VideoCipher::new(key).context("invalid video key")?,
    };
    while !stop.load(Ordering::Acquire) && last.elapsed() < Duration::from_secs(12) {
        while let Some(event) = enet.service()? {
            match event {
                Event::Connect { peer, data } if data == connect && peer_id.is_none() => {
                    peer_id = Some(peer.id());
                    eprintln!("Control connected");
                }
                Event::Connect { peer, .. } => peer.disconnect_now(0),
                Event::Disconnect { peer, .. } if Some(peer.id()) == peer_id => return Ok(()),
                Event::Receive { peer, packet, .. } if Some(peer.id()) == peer_id => {
                    input.receive(key, packet.data())?;
                }
                _ => {}
            }
        }
        let mut msg = [0u8; 256];
        match video.recv_from(&mut msg) {
            Ok((20, addr)) if &msg[..16] == ping && dest.is_none_or(|d| d == addr) => {
                dest = Some(addr);
                last = Instant::now();
            }
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => return Ok(()),
            Err(e) if e.kind() != io::ErrorKind::WouldBlock => return Err(e.into()),
            _ => {}
        }
        if let (Some(_), Some(addr)) = (peer_id, dest) {
            if capture.is_none() {
                capture = Some(Capture::start(mode)?);
                sound = Some(crate::audio::Worker::start(
                    audio_socket.take().context("missing audio socket")?,
                    addr.ip(),
                    ping,
                    key,
                    key_id,
                    mode.audio_ms,
                )?);
                received_frame = Instant::now();
            }
            if let Some(worker) = sound.as_mut() {
                worker.check()?;
            }
            match capture.as_ref().unwrap().frames.try_recv() {
                Ok(frame) => {
                    sender.send(&video, addr, &frame, mode)?;
                    received_frame = Instant::now();
                }
                Err(mpsc::TryRecvError::Disconnected) => anyhow::bail!("capture/encoder stopped"),
                _ => ensure!(
                    received_frame.elapsed() < Duration::from_secs(10),
                    "desktop capture timed out"
                ),
            }
        }
        thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const SDP: &str = "a=x-nv-vqos[0].bitStreamFormat:0\r\na=x-ss-general.encryptionEnabled:7\r\na=x-nv-aqos.packetDuration:5\r\na=x-nv-audio.surround.numChannels:2\r\na=x-nv-video[0].clientViewportWd:1280\r\na=x-nv-video[0].clientViewportHt:720\r\na=x-nv-video[0].maxFPS:30\r\na=x-nv-video[0].encoderCscMode:3\r\na=x-nv-video[0].packetSize:1024\r\n";
    #[test]
    fn accepts_encrypted_avc_and_rejects_unsupported_offers() {
        let mode = Mode::from_sdp(SDP).unwrap();
        assert_eq!(
            (mode.width, mode.height, mode.fps, mode.packet),
            (1280, 720, 30, 1024)
        );
        for (from, to) in [
            ("Enabled:7", "Enabled:3"),
            ("Format:0", "Format:1"),
            ("Wd:1280", "Wd:1279"),
            ("Size:1024", "Size:16"),
            ("maxFPS", "missing"),
        ] {
            assert!(Mode::from_sdp(&SDP.replace(from, to)).is_err());
        }
    }
}
