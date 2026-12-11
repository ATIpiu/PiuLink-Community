#![allow(dead_code)]

//! 4-layer anti-loop clipboard suppressor state machine.
//!
//! Layers:
//! 1. **OS clipboard sequence number suppression**: tracks recent `GetClipboardSequenceNumber`
//!    values produced by remote writes (ring of 16) so echoed notifications are ignored without
//!    re-reading or looping.
//! 2. **32-entry content fingerprint ring buffer (hash + TTL)**: records SHA-256 digests of the
//!    last 32 remote writes (with 60s TTL; the currently armed remote write stays suppressed until
//!    local content changes or the clipboard is genuinely cleared).
//! 3. **Perceptual / normalized image hash guard**: computes a `64×64` premultiplied RGBA hash
//!    with `& 0xF8` channel masking (absorbing ±7/255 color-management / re-encoding drift and
//!    cleared transparent RGB channels) within a 3s perceptual window, and learns re-encoded exact
//!    digests on first match.
//! 4. **1000ms empty-read debounce guard**: transient empty reads within 1000ms of a remote write
//!    do not wipe suppression state; empty reads after 1000ms clear all suppression state.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// Default empty-read debounce window after a remote write (1000ms).
pub const CLIPBOARD_LOOP_SUPPRESSION_WINDOW_MS: u64 = 1_000;
/// Default empty-read debounce duration (1000ms).
pub const CLIPBOARD_LOOP_SUPPRESSION_WINDOW: Duration =
    Duration::from_millis(CLIPBOARD_LOOP_SUPPRESSION_WINDOW_MS);
/// Capacity of the content fingerprint ring buffer (Layer 2).
pub const CLIPBOARD_FINGERPRINT_POOL_CAPACITY: usize = 32;
/// TTL for historical entries in the 32-entry fingerprint ring buffer (Layer 2).
pub const CLIPBOARD_FINGERPRINT_HISTORY_TTL: Duration = Duration::from_secs(60);
/// Time window during which perceptual image hashes participate in echo matching (Layer 3).
pub const CLIPBOARD_PERCEPTUAL_MATCH_WINDOW: Duration = Duration::from_secs(3);
/// Capacity of the OS sequence number suppression ring (Layer 1).
pub const CLIPBOARD_SEQUENCE_POOL_CAPACITY: usize = 16;
/// Side length of the downsampled thumbnail used for perceptual image hashing.
pub const PERCEPTUAL_HASH_SIDE: u32 = 64;
/// Per-channel bitmask keeping top 5 bits and discarding low 3 bits (±7/255 tolerance).
pub const PERCEPTUAL_CHANNEL_MASK: u8 = 0xF8;

const TEXT_DIGEST_DOMAIN: &[u8] = b"piulink:clipboard:text:v1:";
const RGBA_DIGEST_DOMAIN: &[u8] = b"piulink:clipboard:rgba:v1:";
const RAW_IMAGE_DIGEST_DOMAIN: &[u8] = b"piulink:clipboard:raw-image:v1:";
const PERCEPTUAL_DIGEST_DOMAIN: &[u8] = b"piulink:clipboard:perceptual64:v1:";

/// 256-bit deterministic content digest (SHA-256).
pub type ClipboardDigest = [u8; 32];

/// Outcome of evaluating a local clipboard read against the 4-layer suppressor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClipboardReadDecision {
    /// Suppressed as an echo of a remote write (matched by Layer 1, Layer 2, or Layer 3).
    SuppressRemoteEcho,
    /// Suppressed because the local clipboard content has not changed since the last observation.
    SuppressUnchangedLocal,
    /// Genuine new local clipboard content that should be synced to the remote peer.
    Emit,
}

impl ClipboardReadDecision {
    pub fn should_emit(self) -> bool {
        self == Self::Emit
    }
}

/// Multi-fingerprint representation of a clipboard payload.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClipboardFingerprintSet {
    /// Exact digests: primary canonical digest (normalized text or decoded RGBA),
    /// optionally followed by raw encoded bytes digest and learned re-encoded digests.
    pub exact: Vec<ClipboardDigest>,
    /// Perceptual/normalized image hash (Layer 3); `None` for text payloads.
    pub perceptual: Option<ClipboardDigest>,
}

impl ClipboardFingerprintSet {
    /// Constructs a fingerprint set from a single exact digest.
    pub fn from_digest(digest: ClipboardDigest) -> Self {
        Self {
            exact: vec![digest],
            perceptual: None,
        }
    }

    /// Constructs a canonical fingerprint set for text (normalizing `\r\n` to `\n`).
    pub fn from_text(text: &str) -> Self {
        Self::from_digest(canonical_text_digest(text))
    }

    /// Constructs a multi-fingerprint set for an RGBA image payload:
    /// canonical RGBA digest + optional raw encoded bytes digest + perceptual 64×64 hash.
    pub fn from_rgba_image(
        width: u32,
        height: u32,
        rgba: &[u8],
        raw_encoded: Option<&[u8]>,
    ) -> Option<Self> {
        let perceptual = perceptual_image_hash(width, height, rgba)?;
        let mut exact = Vec::with_capacity(2);
        exact.push(canonical_rgba_digest(width, height, rgba));
        if let Some(raw) = raw_encoded {
            exact.push(raw_image_digest(raw));
        }
        Some(Self {
            exact,
            perceptual: Some(perceptual),
        })
    }

    /// Returns the primary canonical exact digest, if any.
    pub fn primary(&self) -> Option<ClipboardDigest> {
        self.exact.first().copied()
    }

    fn exact_intersects(&self, other: &Self) -> bool {
        self.exact.iter().any(|hash| other.exact.contains(hash))
    }

    fn perceptual_matches(&self, other: &Self) -> bool {
        matches!((self.perceptual, other.perceptual), (Some(a), Some(b)) if a == b)
    }

    /// Absorbs newly observed exact digests into this record (capped at 8) after a perceptual match,
    /// so subsequent reads of the re-encoded image continue matching by exact digest past the 3s window.
    fn absorb_exact(&mut self, other: &Self) {
        for hash in &other.exact {
            if self.exact.len() >= 8 {
                break;
            }
            if !self.exact.contains(hash) {
                self.exact.push(*hash);
            }
        }
    }
}

/// Computes the canonical SHA-256 digest of text (normalizing `\r\n` to `\n`).
pub fn canonical_text_digest(text: &str) -> ClipboardDigest {
    let mut hasher = Sha256::new();
    hasher.update(TEXT_DIGEST_DOMAIN);
    if text.contains("\r\n") {
        let normalized = text.replace("\r\n", "\n");
        hasher.update(normalized.as_bytes());
    } else {
        hasher.update(text.as_bytes());
    }
    hasher.finalize()
}

/// Computes the canonical SHA-256 digest of decoded RGBA pixels and dimensions.
pub fn canonical_rgba_digest(width: u32, height: u32, rgba: &[u8]) -> ClipboardDigest {
    let mut hasher = Sha256::new();
    hasher.update(RGBA_DIGEST_DOMAIN);
    hasher.update(&width.to_le_bytes());
    hasher.update(&height.to_le_bytes());
    hasher.update(rgba);
    hasher.finalize()
}

/// Computes the SHA-256 digest of raw encoded image bytes (e.g. PNG/DIB).
pub fn raw_image_digest(raw: &[u8]) -> ClipboardDigest {
    let mut hasher = Sha256::new();
    hasher.update(RAW_IMAGE_DIGEST_DOMAIN);
    hasher.update(raw);
    hasher.finalize()
}

/// Computes the Layer 3 perceptual / normalized image hash:
/// 1. Premultiplies RGB by alpha so fully transparent pixels normalize to `(0, 0, 0, 0)`.
/// 2. Resamples to `64×64` via bilinear interpolation.
/// 3. Masks each channel byte with `& 0xF8` (tolerating ±7/255 color-space / re-encoding drift).
/// 4. Hashes domain + original `(width, height)` + masked `64×64` RGBA buffer.
///
/// Returns `None` if dimensions are zero, overflow, or `rgba.len() != width * height * 4`.
pub fn perceptual_image_hash(width: u32, height: u32, rgba: &[u8]) -> Option<ClipboardDigest> {
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if width == 0 || height == 0 || rgba.len() != expected {
        return None;
    }

    let mut premultiplied = rgba.to_vec();
    for px in premultiplied.chunks_exact_mut(4) {
        let alpha = u16::from(px[3]);
        for channel in &mut px[..3] {
            *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
        }
    }

    let side = PERCEPTUAL_HASH_SIDE as usize;
    let src_w = width as usize;
    let src_h = height as usize;
    let mut masked = vec![0u8; side * side * 4];

    for dy in 0..side {
        let sy = ((dy as f64 + 0.5) * (src_h as f64) / (side as f64)) - 0.5;
        let y0 = sy.floor().clamp(0.0, (src_h - 1) as f64) as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let fy = (sy - y0 as f64).clamp(0.0, 1.0);

        for dx in 0..side {
            let sx = ((dx as f64 + 0.5) * (src_w as f64) / (side as f64)) - 0.5;
            let x0 = sx.floor().clamp(0.0, (src_w - 1) as f64) as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let fx = (sx - x0 as f64).clamp(0.0, 1.0);

            let i00 = (y0 * src_w + x0) * 4;
            let i10 = (y0 * src_w + x1) * 4;
            let i01 = (y1 * src_w + x0) * 4;
            let i11 = (y1 * src_w + x1) * 4;
            let dst = (dy * side + dx) * 4;

            for c in 0..4 {
                let top = f64::from(premultiplied[i00 + c]) * (1.0 - fx)
                    + f64::from(premultiplied[i10 + c]) * fx;
                let bot = f64::from(premultiplied[i01 + c]) * (1.0 - fx)
                    + f64::from(premultiplied[i11 + c]) * fx;
                let val = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
                masked[dst + c] = val & PERCEPTUAL_CHANNEL_MASK;
            }
        }
    }

    let mut hasher = Sha256::new();
    hasher.update(PERCEPTUAL_DIGEST_DOMAIN);
    hasher.update(&width.to_le_bytes());
    hasher.update(&height.to_le_bytes());
    hasher.update(&masked);
    Some(hasher.finalize())
}

#[derive(Clone, Debug)]
struct RemoteWriteRecord {
    fingerprints: ClipboardFingerprintSet,
    written_at: Instant,
}

impl RemoteWriteRecord {
    fn matches_and_learn(
        &mut self,
        read: &ClipboardFingerprintSet,
        now: Instant,
        ignore_ttl: bool,
    ) -> bool {
        let age = now.saturating_duration_since(self.written_at);
        if (ignore_ttl || age < CLIPBOARD_FINGERPRINT_HISTORY_TTL)
            && self.fingerprints.exact_intersects(read)
        {
            return true;
        }
        if age < CLIPBOARD_PERCEPTUAL_MATCH_WINDOW && self.fingerprints.perceptual_matches(read) {
            self.fingerprints.absorb_exact(read);
            return true;
        }
        false
    }
}

/// 4-layer anti-loop clipboard suppressor.
#[derive(Clone, Debug)]
pub struct ClipboardSuppressor {
    suppression_window: Duration,
    /// Layer 1: recent OS clipboard sequence numbers resulting from remote writes.
    remote_write_sequences: VecDeque<u64>,
    /// Layer 2 & 3 (armed): most recent remote write, suppressed until local content changes.
    armed: Option<RemoteWriteRecord>,
    /// Layer 2 & 3 (ring buffer): last 32 remote writes with 60s exact TTL and 3s perceptual window.
    history: VecDeque<RemoteWriteRecord>,
    /// Last observed local payload fingerprints for local unchanged deduplication.
    last_observed_local: Option<ClipboardFingerprintSet>,
}

impl Default for ClipboardSuppressor {
    fn default() -> Self {
        Self::new(CLIPBOARD_LOOP_SUPPRESSION_WINDOW)
    }
}

impl ClipboardSuppressor {
    /// Creates a suppressor with the given empty-read debounce window (Layer 4).
    pub fn new(suppression_window: Duration) -> Self {
        Self {
            suppression_window,
            remote_write_sequences: VecDeque::with_capacity(CLIPBOARD_SEQUENCE_POOL_CAPACITY),
            armed: None,
            history: VecDeque::with_capacity(CLIPBOARD_FINGERPRINT_POOL_CAPACITY),
            last_observed_local: None,
        }
    }

    /// Layer 1: records an OS clipboard sequence number observed after a remote write.
    pub fn record_remote_write_sequence(&mut self, seq: u64) {
        if seq == 0 {
            return;
        }
        if self.remote_write_sequences.contains(&seq) {
            return;
        }
        if self.remote_write_sequences.len() >= CLIPBOARD_SEQUENCE_POOL_CAPACITY {
            let _ = self.remote_write_sequences.pop_front();
        }
        self.remote_write_sequences.push_back(seq);
    }

    /// Layer 1: returns `true` if `seq` matches a recorded remote-write OS sequence number.
    pub fn is_remote_write_sequence(&self, seq: Option<u64>) -> bool {
        seq.is_some_and(|s| s != 0 && self.remote_write_sequences.contains(&s))
    }

    /// Records a remote write by single exact digest (Layer 2 + Layer 4).
    pub fn record_remote_write(&mut self, digest: ClipboardDigest, now: Instant) {
        self.record_remote_write_set(ClipboardFingerprintSet::from_digest(digest), now);
    }

    /// Records a remote text write with optional OS sequence number (Layers 1, 2, 4).
    pub fn record_remote_text(&mut self, text: &str, seq: Option<u64>, now: Instant) {
        self.record_remote_write_with_sequence(ClipboardFingerprintSet::from_text(text), seq, now);
    }

    /// Records a remote RGBA image write with optional raw bytes and OS sequence (Layers 1, 2, 3, 4).
    pub fn record_remote_image(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        raw_encoded: Option<&[u8]>,
        seq: Option<u64>,
        now: Instant,
    ) -> bool {
        let Some(fingerprints) =
            ClipboardFingerprintSet::from_rgba_image(width, height, rgba, raw_encoded)
        else {
            return false;
        };
        self.record_remote_write_with_sequence(fingerprints, seq, now);
        true
    }

    /// Records a remote write fingerprint set and optional OS sequence number.
    pub fn record_remote_write_with_sequence(
        &mut self,
        fingerprints: ClipboardFingerprintSet,
        seq: Option<u64>,
        now: Instant,
    ) {
        if let Some(s) = seq {
            self.record_remote_write_sequence(s);
        }
        self.record_remote_write_set(fingerprints, now);
    }

    /// Records a remote write fingerprint set into the armed slot and 32-entry ring buffer.
    pub fn record_remote_write_set(&mut self, fingerprints: ClipboardFingerprintSet, now: Instant) {
        let record = RemoteWriteRecord {
            fingerprints: fingerprints.clone(),
            written_at: now,
        };
        if self.history.len() >= CLIPBOARD_FINGERPRINT_POOL_CAPACITY {
            let _ = self.history.pop_front();
        }
        self.history.push_back(record.clone());
        self.armed = Some(record);
        self.last_observed_local = Some(fingerprints);
    }

    /// Layer 4: returns `true` if `now` is still within the empty-read debounce window
    /// following the most recent armed remote write.
    pub fn is_within_suppression_window(&self, now: Instant) -> bool {
        self.armed.as_ref().is_some_and(|record| {
            now.saturating_duration_since(record.written_at) < self.suppression_window
        })
    }

    /// Returns the primary digest of the currently armed remote write, if any.
    pub fn last_suppressed_digest(&self) -> Option<ClipboardDigest> {
        self.armed
            .as_ref()
            .and_then(|record| record.fingerprints.primary())
    }

    /// Returns the current number of entries in the Layer 2 fingerprint ring buffer.
    pub fn fingerprint_pool_len(&self) -> usize {
        self.history.len()
    }

    /// Layer 4: handles an empty clipboard read.
    ///
    /// Within the 1000ms debounce window after a remote write, all suppression state is preserved
    /// to survive transient empty-clipboard windows while the OS or another app swaps formats.
    /// Outside the debounce window, the clipboard is treated as genuinely cleared and all state
    /// is reset so any subsequent copy emits cleanly.
    pub fn on_empty_read(&mut self, now: Instant) {
        if self.is_within_suppression_window(now) {
            return;
        }
        self.armed = None;
        self.history.clear();
        self.remote_write_sequences.clear();
        self.last_observed_local = None;
    }

    /// Handles a clipboard containing non-text/non-image custom formats: clears only the
    /// local-observation deduplication slot while preserving all remote anti-loop state.
    pub fn on_non_payload_format(&mut self) {
        self.last_observed_local = None;
    }

    fn matches_remote_echo(&mut self, read: &ClipboardFingerprintSet, now: Instant) -> bool {
        if let Some(armed) = self.armed.as_mut() {
            if armed.matches_and_learn(read, now, true) {
                return true;
            }
        }
        self.history
            .iter_mut()
            .rev()
            .any(|record| record.matches_and_learn(read, now, false))
    }

    /// Evaluates a single-digest read without an OS sequence number.
    pub fn evaluate_read(
        &mut self,
        digest: ClipboardDigest,
        deduplicate_local: bool,
        now: Instant,
    ) -> ClipboardReadDecision {
        self.evaluate_read_set(
            &ClipboardFingerprintSet::from_digest(digest),
            deduplicate_local,
            now,
        )
    }

    /// Evaluates a multi-fingerprint read without an OS sequence number (Layers 2 & 3).
    pub fn evaluate_read_set(
        &mut self,
        read: &ClipboardFingerprintSet,
        deduplicate_local: bool,
        now: Instant,
    ) -> ClipboardReadDecision {
        self.evaluate_read_with_sequence(read, None, deduplicate_local, now)
    }

    /// Evaluates a read through all active suppression layers (Layers 1, 2, 3 + local dedup).
    pub fn evaluate_read_with_sequence(
        &mut self,
        read: &ClipboardFingerprintSet,
        seq: Option<u64>,
        deduplicate_local: bool,
        now: Instant,
    ) -> ClipboardReadDecision {
        // Layer 1: OS clipboard sequence number suppression.
        if self.is_remote_write_sequence(seq) {
            return ClipboardReadDecision::SuppressRemoteEcho;
        }
        if read.exact.is_empty() && read.perceptual.is_none() {
            return ClipboardReadDecision::SuppressUnchangedLocal;
        }
        // Layer 2 (armed + 32-entry ring buffer) & Layer 3 (perceptual image hash + learning).
        if self.matches_remote_echo(read, now) {
            return ClipboardReadDecision::SuppressRemoteEcho;
        }
        // Genuine local change: disarm current remote echo lock.
        self.armed = None;
        if deduplicate_local
            && self
                .last_observed_local
                .as_ref()
                .is_some_and(|last| last.exact_intersects(read))
        {
            return ClipboardReadDecision::SuppressUnchangedLocal;
        }
        self.last_observed_local = Some(read.clone());
        ClipboardReadDecision::Emit
    }
}

/// Minimal, zero-dependency FIPS 180-4 SHA-256 implementation for deterministic fingerprints.
pub(super) struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffer_len: usize,
    total_len: u64,
}

impl Sha256 {
    const INIT: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    const K: [u32; 64] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
        0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
        0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
        0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
        0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
        0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
        0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
        0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
        0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
        0xc671_78f2,
    ];

    pub(super) fn new() -> Self {
        Self {
            state: Self::INIT,
            buffer: [0u8; 64],
            buffer_len: 0,
            total_len: 0,
        }
    }

    pub(super) fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);

        if self.buffer_len > 0 {
            let take = (64 - self.buffer_len).min(data.len());
            self.buffer[self.buffer_len..self.buffer_len + take].copy_from_slice(&data[..take]);
            self.buffer_len += take;
            data = &data[take..];
            if self.buffer_len == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buffer_len = 0;
            }
        }

        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }

        if !data.is_empty() {
            self.buffer[..data.len()].copy_from_slice(data);
            self.buffer_len = data.len();
        }
    }

    pub(super) fn finalize(mut self) -> ClipboardDigest {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buffer[self.buffer_len] = 0x80;
        self.buffer_len += 1;

        if self.buffer_len > 56 {
            self.buffer[self.buffer_len..].fill(0);
            let block = self.buffer;
            self.compress(&block);
            self.buffer_len = 0;
        }

        self.buffer[self.buffer_len..56].fill(0);
        self.buffer[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buffer;
        self.compress(&block);

        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(Self::K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}
