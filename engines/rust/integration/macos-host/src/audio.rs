//! Session-owned stereo Opus audio over the existing encrypted GameStream wire.
use crate::{control::media_crypto, media_udp::Endpoint};
use anyhow::{ensure, Context, Result};
use piulink_macos_capture::pl_audio_encode;
use std::{
    io::{self, BufReader, Read},
    net::SocketAddr,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[path = "../../wire/audio_sender.rs"]
mod audio_sender;

const AUDIO_BITRATE: u32 = 128_000;
const DATAGRAM_BYTES: usize = 1400;
const RTP_BYTES: usize = 12;
const REPAIR_BYTES: usize = 24;
const CIPHER_BYTES: usize = (DATAGRAM_BYTES - REPAIR_BYTES) / 16 * 16;
const ENDPOINT_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct Audio {
    cancelled: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Audio {
    pub(crate) fn start(
        helper: &Path,
        endpoint: Endpoint,
        key: [u8; 16],
        key_id: u32,
        packet_ms: u32,
        stop: Arc<AtomicBool>,
    ) -> Result<Self> {
        ensure!(
            helper.is_file(),
            "macOS system audio capture helper is missing"
        );
        let mut packetizer = Packetizer::new(key, key_id, packet_ms)?;
        let helper = helper.to_owned();
        let cancelled = Arc::new(AtomicBool::new(false));
        let running = cancelled.clone();
        let worker = thread::Builder::new()
            .name("piulink-macos-audio".into())
            .spawn(move || {
                let active = || !running.load(Ordering::Acquire) && !stop.load(Ordering::Acquire);
                let result = (|| {
                    let deadline = Instant::now() + ENDPOINT_TIMEOUT;
                    while active() {
                        if let Some(target) = endpoint.wait(Duration::from_millis(40))? {
                            return transmit(&helper, &endpoint, target, &mut packetizer, &active);
                        }
                        ensure!(Instant::now() < deadline, "no authenticated audio endpoint");
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    eprintln!("System audio stopped: {error:#}");
                }
            })?;
        Ok(Self {
            cancelled,
            worker: Some(worker),
        })
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

fn transmit(
    helper: &Path,
    endpoint: &Endpoint,
    target: SocketAddr,
    packetizer: &mut Packetizer,
    active: &impl Fn() -> bool,
) -> Result<()> {
    let mut source = Source::start(helper, packetizer.milliseconds, packetizer.opus_bytes)?;
    let period = Duration::from_millis(u64::from(packetizer.milliseconds));
    let mut next = Instant::now();
    while active() {
        let packet = match source
            .frames
            .as_ref()
            .unwrap()
            .recv_timeout(Duration::from_millis(40))
        {
            Ok(packet) => packet?,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                // A failed helper normally exits before streaming any bytes.
                let status = source.child.try_wait()?;
                anyhow::bail!(
                    "audio capture ended{}",
                    status
                        .map(|status| format!(" with {status}"))
                        .unwrap_or_default()
                );
            }
        };
        while active() {
            let delay = next.saturating_duration_since(Instant::now());
            if delay.is_zero() {
                break;
            }
            thread::park_timeout(delay);
        }
        if !active() {
            break;
        }
        for datagram in packetizer.packetize(&packet)? {
            match endpoint.socket().send_to(&datagram, target) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
        }
        let now = Instant::now();
        next += period;
        if next <= now {
            next = now + period;
        }
    }
    Ok(())
}

struct Source {
    child: Child,
    frames: Option<mpsc::Receiver<Result<Vec<u8>>>>,
    reader: Option<JoinHandle<()>>,
}

impl Source {
    fn start(helper: &Path, packet_ms: u32, bytes: usize) -> Result<Self> {
        let mut child = Command::new(helper)
            .arg("--packet-ms")
            .arg(packet_ms.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .context("launch system audio capture")?;
        let stdout = child.stdout.take().expect("piped audio stdout");
        let (sender, frames) = mpsc::sync_channel(16);
        let reader = thread::Builder::new()
            .name("piulink-macos-opus".into())
            .spawn(move || {
                let mut stdout = BufReader::new(stdout);
                loop {
                    let packet = read_packet(&mut stdout, bytes);
                    let failed = packet.is_err();
                    if sender.send(packet).is_err() || failed {
                        break;
                    }
                }
            });
        let reader = match reader {
            Ok(reader) => reader,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.into());
            }
        };
        Ok(Self {
            child,
            frames: Some(frames),
            reader: Some(reader),
        })
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // Close both sides before joining, whether capture waits for the next
        // PCM buffer or its reader is blocked by a full queue.
        drop(self.frames.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn read_packet(input: &mut impl Read, bytes: usize) -> Result<Vec<u8>> {
    let mut prefix = [0; 4];
    input
        .read_exact(&mut prefix)
        .context("read Opus packet length")?;
    ensure!(
        u32::from_be_bytes(prefix) as usize == bytes,
        "unexpected Opus packet size"
    );
    let mut packet = vec![0; bytes];
    input.read_exact(&mut packet).context("read Opus packet")?;
    Ok(packet)
}

struct Packetizer {
    key: Zeroizing<[u8; 16]>,
    key_id: u32,
    milliseconds: u32,
    opus_bytes: usize,
    sequence: u16,
    timestamp: u32,
    shards: [[u8; CIPHER_BYTES]; 6],
}

impl Packetizer {
    fn new(key: [u8; 16], key_id: u32, milliseconds: u32) -> Result<Self> {
        ensure!(
            matches!(milliseconds, 5 | 10 | 20 | 40 | 60),
            "unsupported Opus packet duration"
        );
        let opus_bytes = (AUDIO_BITRATE / 8_000 * milliseconds) as usize;
        ensure!(
            opus_bytes < CIPHER_BYTES,
            "Opus packet exceeds the audio datagram size"
        );
        Ok(Self {
            key: Zeroizing::new(key),
            key_id,
            milliseconds,
            opus_bytes,
            sequence: 0,
            timestamp: 0,
            shards: [[0; CIPHER_BYTES]; 6],
        })
    }

    fn packetize(&mut self, opus: &[u8]) -> Result<Vec<Vec<u8>>> {
        ensure!(opus.len() == self.opus_bytes, "unexpected Opus packet size");
        let sequence = self.sequence;
        let timestamp = self.timestamp;
        let mut iv = [0; 16];
        audio_sender::pl_audio_iv(&mut iv, self.key_id, sequence);
        let shard = &mut self.shards[usize::from(sequence % 4)];
        // These valid and nonoverlapping buffers are fully owned by this worker.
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
        let mut header = [0; RTP_BYTES];
        let repair = audio_sender::pl_audio_data(
            &mut header,
            &mut self.sequence,
            &mut self.timestamp,
            self.milliseconds,
        );
        let mut data = Vec::with_capacity(RTP_BYTES + length);
        data.extend_from_slice(&header);
        data.extend_from_slice(&shard[..length]);
        let mut packets = vec![data];
        if repair {
            let pointers = self.shards.each_mut().map(|shard| shard.as_mut_ptr());
            // All six distinct shards contain at least length bytes.
            ensure!(
                unsafe { pl_audio_encode(pointers.as_ptr(), length as u32) } == 0,
                "audio FEC failed"
            );
            for index in 0..2 {
                let mut header = [0; REPAIR_BYTES];
                audio_sender::pl_audio_parity(
                    &mut header,
                    sequence,
                    timestamp,
                    self.milliseconds,
                    index,
                );
                let mut packet = Vec::with_capacity(REPAIR_BYTES + length);
                packet.extend_from_slice(&header);
                packet.extend_from_slice(&self.shards[4 + usize::from(index)][..length]);
                packets.push(packet);
            }
        }
        Ok(packets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_opus_data_and_repair_use_matching_shard_sizes() {
        let key = [8; 16];
        let mut packetizer = Packetizer::new(key, 99, 5).unwrap();
        for sequence in 0..4u16 {
            let opus = vec![sequence as u8; 80];
            let datagrams = packetizer.packetize(&opus).unwrap();
            assert_eq!(datagrams.len(), if sequence == 3 { 3 } else { 1 });
            let encrypted = &datagrams[0][RTP_BYTES..];
            let mut iv = [0; 16];
            audio_sender::pl_audio_iv(&mut iv, 99, sequence);
            let mut clear = [0; CIPHER_BYTES];
            let bytes = unsafe {
                media_crypto::pl_opus_crypt(
                    key.as_ptr(),
                    key.len(),
                    iv.as_ptr(),
                    false,
                    encrypted.as_ptr(),
                    encrypted.len(),
                    clear.as_mut_ptr(),
                    clear.len(),
                )
            };
            assert_eq!(&clear[..bytes as usize], opus);
            assert_eq!(&datagrams[0][..4], &[128, 97, 0, sequence as u8]);
            for (index, repair) in datagrams[1..].iter().enumerate() {
                assert_eq!(repair.len(), REPAIR_BYTES + encrypted.len());
                assert_eq!(&repair[12..16], &[index as u8, 97, 0, 0]);
            }
        }
    }

    #[test]
    fn framed_opus_reader_rejects_bad_lengths_and_short_payloads() {
        assert_eq!(read_packet(&mut &b"\0\0\0\x02ab"[..], 2).unwrap(), b"ab");
        assert!(read_packet(&mut &b"\0\0\0\x03ab"[..], 2).is_err());
        assert!(read_packet(&mut &b"\0\0\0\x02a"[..], 2).is_err());
    }
}
