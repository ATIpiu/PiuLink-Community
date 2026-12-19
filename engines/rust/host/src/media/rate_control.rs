use super::{cursor, hdr, LiveCapture};
use crate::control_transport::Endpoint;
use crate::video_control::{extension, Extension, RateRequest};
use anyhow::{ensure, Context, Result};
use std::{
    collections::VecDeque,
    sync::{mpsc, Arc},
    thread,
};

#[derive(Default)]
pub(super) struct RateControl {
    sequence: u64,
    capabilities_requested: bool,
    bitrate_requested: bool,
    pending: VecDeque<RateRequest>,
    applying: Option<(u32, mpsc::Receiver<u32>)>,
    screen_blanker: crate::display_power::HostScreenBlanker,
    lock_on_disconnect: bool,
}

impl RateControl {
    pub(super) fn receive(
        &mut self,
        operation: u32,
        value: u32,
        cursor: &mut cursor::Session,
        endpoint: &Endpoint,
        key: &[u8; 16],
    ) -> Result<()> {
        match extension(operation, value) {
            Some(Extension::Reply(value)) => self.reply(operation, value, endpoint, key)?,
            Some(Extension::Capabilities) => self.capabilities_requested = true,
            Some(Extension::CursorHidden(hidden)) => {
                let ack = cursor.request(operation, hidden);
                self.reply(operation, ack, endpoint, key)?;
                eprintln!("Local cursor request: hidden={hidden}, acknowledgement={ack}");
            }
            Some(Extension::HostScreenOff(off)) => {
                let ok = self.screen_blanker.set_enabled(off);
                let ack = crate::display_power::screen_off_ack(off, ok);
                self.reply(operation, ack, endpoint, key)?;
                eprintln!("Host screen off request: off={off}, acknowledgement={ack}");
            }
            Some(Extension::LockOnDisconnect(enabled)) => {
                self.lock_on_disconnect = enabled;
                let ack = if enabled { 2 } else { 1 };
                self.reply(operation, ack, endpoint, key)?;
                eprintln!("Host lock on disconnect request: enabled={enabled}, acknowledgement={ack}");
            }
            Some(Extension::CurrentBitrate) => self.bitrate_requested = true,
            Some(Extension::Change(request)) => {
                if matches!(
                    (request, self.pending.back()),
                    (RateRequest::Manual(_), Some(RateRequest::Manual(_)))
                ) {
                    *self.pending.back_mut().unwrap() = request;
                } else if self.pending.len() < 16 {
                    self.pending.push_back(request);
                } else {
                    self.reply(operation, 0, endpoint, key)?;
                }
            }
            None => {}
        }
        Ok(())
    }

    pub(super) fn poll(
        &mut self,
        live: &Arc<LiveCapture>,
        native: bool,
        endpoint: &Endpoint,
        key: &[u8; 16],
    ) -> Result<()> {
        self.poll_with_reply(live, native, |this, op, value| {
            this.reply(op, value, endpoint, key)
        })
    }

    fn poll_with_reply(
        &mut self,
        live: &Arc<LiveCapture>,
        native: bool,
        mut reply_fn: impl FnMut(&mut Self, u32, u32) -> Result<()>,
    ) -> Result<()> {
        if self.capabilities_requested {
            // Only native NVENC/AMF encoders support glitch-free live bitrate changes (bit 0 = 1),
            // while remote cursor hiding (bit 2 = 4) remains supported across all capture backends.
            // Advertising live bitrate for FFmpeg-backed encoders (QSV/Software) causes
            // auto-bitrate to repeatedly respawn capture+encoder processes and stall FPS.
            reply_fn(self, 0, if native { 5 } else { 4 })?;
            self.capabilities_requested = false;
        }
        if let Some((operation, result)) = &self.applying {
            let confirmed = match result.try_recv() {
                Ok(value) => value,
                Err(mpsc::TryRecvError::Empty) => return Ok(()),
                Err(mpsc::TryRecvError::Disconnected) => 0,
            };
            let op = *operation;
            self.applying = None;
            reply_fn(self, op, confirmed)?;
        }
        if self.bitrate_requested {
            if !native {
                reply_fn(self, 2, 0)?;
                self.bitrate_requested = false;
            } else if let Some(bitrate) = live.bitrate() {
                reply_fn(self, 2, bitrate)?;
                eprintln!("Live encoder bitrate readback {bitrate} kbps");
                self.bitrate_requested = false;
            }
        }
        if let Some(request) = self.pending.pop_front() {
            let op = request.operation();
            if !native {
                // Non-native FFmpeg encoders (QSV/Software) cannot change bitrate without
                // respawning capture + encoder processes, which causes severe frame drops.
                reply_fn(self, op, 0)?;
                return Ok(());
            }
            // The encoder replacement waits for this media thread to send its
            // first keyframe. Keep ENet, audio and the current picture moving.
            let live = live.clone();
            let (reply, result) = mpsc::channel();
            let started = thread::Builder::new()
                .name("video-bitrate".into())
                .spawn(move || {
                    let applied = match live.change_rate(request) {
                        Ok(()) => request.confirmed(),
                        Err(error) => {
                            eprintln!("Encoder change {request:?} declined: {error}");
                            0
                        }
                    };
                    let _ = reply.send(applied);
                });
            if started.is_ok() {
                self.applying = Some((op, result));
            } else {
                reply_fn(self, op, 0)?;
            }
        }
        Ok(())
    }

    pub(super) fn reply(
        &mut self,
        operation: u32,
        value: u32,
        endpoint: &Endpoint,
        key: &[u8; 16],
    ) -> Result<()> {
        let mut payload = [0; 8];
        payload[..4].copy_from_slice(&operation.to_le_bytes());
        payload[4..].copy_from_slice(&value.to_le_bytes());
        self.send(0x55a1, &payload, endpoint, key)?;
        if operation == 1 {
            eprintln!("Live encoder bitrate ACK {value} kbps");
        } else if operation == 3 {
            eprintln!("Content-adaptive encoder ACK {value}");
        }
        Ok(())
    }

    pub(super) fn hdr(
        &mut self,
        metadata: Option<hdr::Metadata>,
        endpoint: &Endpoint,
        key: &[u8; 16],
    ) -> Result<()> {
        self.send(hdr::CONTROL_TYPE, &hdr::Metadata::payload(metadata), endpoint, key)?;
        eprintln!("HDR display mode: {}", metadata.is_some());
        Ok(())
    }

    pub(super) fn send(
        &mut self,
        kind: u16,
        payload: &[u8],
        endpoint: &Endpoint,
        key: &[u8; 16],
    ) -> Result<()> {
        let seq = self
            .sequence
            .try_into()
            .context("outgoing control sequence exhausted")?;
        self.sequence += 1;
        let size = u16::try_from(payload.len())?;
        let mut record = vec![0; 28 + payload.len()];
        record[24..26].copy_from_slice(&kind.to_le_bytes());
        record[26..28].copy_from_slice(&size.to_le_bytes());
        record[28..].copy_from_slice(payload);
        ensure!(
            crate::media_crypto::control(key, true, true, seq, &mut record),
            "encoding control reply"
        );
        endpoint.send(record).context("sending control reply")
    }
}

impl Drop for RateControl {
    fn drop(&mut self) {
        if self.lock_on_disconnect {
            lock_workstation_on_disconnect();
        }
    }
}

#[cfg(windows)]
fn lock_workstation_on_disconnect() {
    #[link(name = "user32")]
    extern "system" {
        fn LockWorkStation() -> i32;
    }
    let ok = unsafe { LockWorkStation() != 0 };
    eprintln!("Host lock on disconnect executed: ok={ok}");
}

#[cfg(not(windows))]
fn lock_workstation_on_disconnect() {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::{Mode, TEST_STEREO_SDP};

    #[test]
    fn non_native_rate_control_preserves_cursor_capability_and_returns_zero_bitrate() {
        let (live, _rx) = LiveCapture::channel();
        let mode = Mode::from_sdp(TEST_STEREO_SDP, None, None).unwrap();
        live.initialized(Some("DISPLAY-1"), mode, None, None, None);
        assert!(live.bitrate().unwrap() > 0);

        let mut rc = RateControl {
            capabilities_requested: true,
            bitrate_requested: true,
            pending: VecDeque::from([RateRequest::Manual(12_000), RateRequest::Adaptive(true)]),
            ..Default::default()
        };
        let mut replies = Vec::new();
        rc.poll_with_reply(&live, false, |_, op, val| {
            replies.push((op, val));
            Ok(())
        })
        .unwrap();
        rc.poll_with_reply(&live, false, |_, op, val| {
            replies.push((op, val));
            Ok(())
        })
        .unwrap();

        assert_eq!(replies, vec![(0, 4), (2, 0), (1, 0), (3, 0)]);
        assert!(!rc.capabilities_requested);
        assert!(!rc.bitrate_requested);
    }

    #[test]
    fn native_rate_control_advertises_bitrate_and_cursor_capabilities() {
        let (live, _rx) = LiveCapture::channel();
        let mode = Mode::from_sdp(TEST_STEREO_SDP, None, None).unwrap();
        let expected_kbps = mode.bitrate_kbps;
        live.initialized(Some("DISPLAY-1"), mode, None, None, None);

        let mut rc = RateControl {
            capabilities_requested: true,
            bitrate_requested: true,
            ..Default::default()
        };
        let mut replies = Vec::new();
        rc.poll_with_reply(&live, true, |_, op, val| {
            replies.push((op, val));
            Ok(())
        })
        .unwrap();

        assert_eq!(replies, vec![(0, 5), (2, expected_kbps)]);
    }
}
