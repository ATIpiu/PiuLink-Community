use super::LiveCapture;
use crate::control_transport::ControlSocket;
use crate::video_control::{extension, Extension, RateRequest};
use anyhow::{ensure, Context, Result};
use rusty_enet::{Packet, Peer};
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
}

impl RateControl {
    pub(super) fn receive(
        &mut self,
        operation: u32,
        value: u32,
        peer: &mut Peer<ControlSocket<'_>>,
        key: &[u8; 16],
    ) -> Result<()> {
        match extension(operation, value) {
            Some(Extension::Reply(value)) => self.reply(operation, value, peer, key)?,
            Some(Extension::Capabilities) => self.capabilities_requested = true,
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
                    self.reply(operation, 0, peer, key)?;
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
        peer: &mut Peer<ControlSocket<'_>>,
        key: &[u8; 16],
    ) -> Result<()> {
        if self.capabilities_requested {
            self.reply(0, if native { 5 } else { 1 }, peer, key)?;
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
            self.reply(op, confirmed, peer, key)?;
        }
        if self.bitrate_requested {
            if let Some(bitrate) = live.bitrate() {
                self.reply(2, bitrate, peer, key)?;
                eprintln!("Live encoder bitrate readback {bitrate} kbps");
                self.bitrate_requested = false;
            }
        }
        if let Some(request) = self.pending.pop_front() {
            let op = request.operation();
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
                self.reply(op, 0, peer, key)?;
            }
        }
        Ok(())
    }

    pub(super) fn reply(
        &mut self,
        operation: u32,
        value: u32,
        peer: &mut Peer<ControlSocket<'_>>,
        key: &[u8; 16],
    ) -> Result<()> {
        let mut payload = [0; 8];
        payload[..4].copy_from_slice(&operation.to_le_bytes());
        payload[4..].copy_from_slice(&value.to_le_bytes());
        self.send(0x55a1, &payload, peer, key)?;
        if operation == 1 {
            eprintln!("Live encoder bitrate ACK {value} kbps");
        } else if operation == 3 {
            eprintln!("Content-adaptive encoder ACK {value}");
        }
        Ok(())
    }

    pub(super) fn hdr(
        &mut self,
        metadata: Option<[u16; 13]>,
        peer: &mut Peer<ControlSocket<'_>>,
        key: &[u8; 16],
    ) -> Result<()> {
        let mut payload = [0; 27];
        if let Some(metadata) = metadata {
            payload[0] = 1;
            for (field, value) in payload[1..].chunks_exact_mut(2).zip(metadata) {
                field.copy_from_slice(&value.to_le_bytes());
            }
        }
        self.send(0x010e, &payload, peer, key)?;
        eprintln!("HDR display mode: {}", metadata.is_some());
        Ok(())
    }

    pub(super) fn send(
        &mut self,
        kind: u16,
        payload: &[u8],
        peer: &mut Peer<ControlSocket<'_>>,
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
        peer.send(0, &Packet::reliable(record))
            .context("sending control reply")
            .map(|_| ())
    }
}
