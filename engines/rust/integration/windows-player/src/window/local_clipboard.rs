use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HWND;
use zeroize::Zeroizing;

#[path = "clipboard_privacy.rs"]
pub(super) mod clipboard_privacy;
#[path = "clipboard_suppressor.rs"]
pub(super) mod clipboard_suppressor;

#[allow(unused_imports)]
pub(super) use clipboard_privacy::{
    clipboard_changed_since, contains_privacy_marker, is_privacy_marker_format,
    system_clipboard_change_sequence, system_clipboard_has_any_format,
    system_clipboard_privacy_marked, CLIPBOARD_PRIVACY_MARKER_FORMATS,
    WIN_CAN_INCLUDE_IN_CLIPBOARD_HISTORY_FORMAT, WIN_CLIPBOARD_VIEWER_IGNORE_FORMAT,
    WIN_EXCLUDE_FROM_MONITOR_FORMAT,
};
#[allow(unused_imports)]
pub(super) use clipboard_suppressor::{
    canonical_rgba_digest, canonical_text_digest, perceptual_image_hash, raw_image_digest,
    ClipboardDigest, ClipboardFingerprintSet, ClipboardReadDecision, ClipboardSuppressor,
    CLIPBOARD_FINGERPRINT_HISTORY_TTL, CLIPBOARD_FINGERPRINT_POOL_CAPACITY,
    CLIPBOARD_LOOP_SUPPRESSION_WINDOW, CLIPBOARD_LOOP_SUPPRESSION_WINDOW_MS,
    CLIPBOARD_PERCEPTUAL_MATCH_WINDOW, CLIPBOARD_SEQUENCE_POOL_CAPACITY,
};

const MAX_TEXT_UNITS: usize = 524_288;

fn decode(units: &[u16]) -> Option<Zeroizing<String>> {
    let end = units
        .iter()
        .take(MAX_TEXT_UNITS + 1)
        .position(|unit| *unit == 0)?;
    if end == 0 {
        return None;
    }
    let text = Zeroizing::new(String::from_utf16(&units[..end]).ok()?);
    if text.contains("\r\n") {
        Some(Zeroizing::new(text.replace("\r\n", "\n")))
    } else {
        Some(text)
    }
}

/// Reads Unicode text from the local Windows clipboard, refusing to read when any
/// password-manager / sensitive privacy marker format is present.
#[cfg(not(test))]
pub(super) fn read(window: HWND) -> Option<Zeroizing<String>> {
    use std::mem::size_of;
    use windows_sys::Win32::System::{
        DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    if clipboard_privacy::system_clipboard_privacy_marked() {
        return None;
    }

    struct Clipboard;
    impl Drop for Clipboard {
        fn drop(&mut self) {
            unsafe { CloseClipboard() };
        }
    }

    unsafe {
        if GetForegroundWindow() != window || OpenClipboard(window) == 0 {
            return None;
        }
        let _clipboard = Clipboard;
        const CF_UNICODETEXT: u32 = 13;
        let block = GetClipboardData(CF_UNICODETEXT);
        if block.is_null() {
            return None;
        }
        let length = (GlobalSize(block) / size_of::<u16>()).min(MAX_TEXT_UNITS + 1);
        let text = GlobalLock(block).cast::<u16>();
        if text.is_null() {
            return None;
        }
        let result = decode(std::slice::from_raw_parts(text, length));
        GlobalUnlock(block);
        result
    }
}

#[cfg(not(test))]
fn current_privacy_marked() -> bool {
    clipboard_privacy::system_clipboard_privacy_marked()
}

#[cfg(not(test))]
fn current_sequence_number() -> Option<u64> {
    clipboard_privacy::system_clipboard_change_sequence()
}

#[cfg(not(test))]
fn current_has_any_format() -> bool {
    clipboard_privacy::system_clipboard_has_any_format()
}

/// Stateful bidirectional clipboard guard combining Windows privacy marker filtering
/// with the 4-layer anti-loop `ClipboardSuppressor`.
#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub(super) struct ClipboardGuard {
    suppressor: ClipboardSuppressor,
    last_seen_sequence: Option<u64>,
}

#[allow(dead_code)]
impl ClipboardGuard {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn with_suppression_window(window: Duration) -> Self {
        Self {
            suppressor: ClipboardSuppressor::new(window),
            last_seen_sequence: None,
        }
    }

    /// Records that remote text was just written to the local clipboard, arming
    /// Layer 1 (current OS sequence number), Layer 2 (32-entry fingerprint ring),
    /// and Layer 4 (1000ms empty-read debounce window).
    pub(super) fn record_remote_write(&mut self, text: &str) {
        self.record_remote_write_at(text, current_sequence_number(), Instant::now());
    }

    /// Deterministic variant of [`Self::record_remote_write`] with explicit sequence and timestamp.
    pub(super) fn record_remote_write_at(
        &mut self,
        text: &str,
        seq: Option<u64>,
        now: Instant,
    ) {
        self.suppressor.record_remote_text(text, seq, now);
        if seq.is_some() {
            self.last_seen_sequence = seq;
        }
    }

    /// Records that a remote RGBA image was written to the local clipboard, arming
    /// Layers 1–4 including the Layer 3 perceptual image hash guard.
    pub(super) fn record_remote_image(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        raw_encoded: Option<&[u8]>,
    ) -> bool {
        self.record_remote_image_at(
            width,
            height,
            rgba,
            raw_encoded,
            current_sequence_number(),
            Instant::now(),
        )
    }

    /// Deterministic variant of [`Self::record_remote_image`] with explicit sequence and timestamp.
    pub(super) fn record_remote_image_at(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        raw_encoded: Option<&[u8]>,
        seq: Option<u64>,
        now: Instant,
    ) -> bool {
        let recorded = self
            .suppressor
            .record_remote_image(width, height, rgba, raw_encoded, seq, now);
        if recorded && seq.is_some() {
            self.last_seen_sequence = seq;
        }
        recorded
    }

    /// Reads local clipboard text through the privacy filter and 4-layer anti-loop guard.
    ///
    /// Returns `Some(text)` only when the clipboard contains non-sensitive, genuine new
    /// local text that should be synced to the remote peer.
    pub(super) fn read_guarded(&mut self, window: HWND) -> Option<Zeroizing<String>> {
        self.read_guarded_at(window, Instant::now())
    }

    /// Deterministic variant of [`Self::read_guarded`] with an explicit timestamp.
    pub(super) fn read_guarded_at(
        &mut self,
        window: HWND,
        now: Instant,
    ) -> Option<Zeroizing<String>> {
        if current_privacy_marked() {
            return None;
        }

        let seq = current_sequence_number();
        // Layer 1: suppress any OS sequence number produced by a remote write.
        if self.suppressor.is_remote_write_sequence(seq) {
            self.last_seen_sequence = seq;
            return None;
        }
        // Fast-path: if the OS sequence number has not changed since the last observed
        // read (and we are not in an unsettled debounce state), skip opening the clipboard.
        if clipboard_privacy::clipboard_changed_since(seq, self.last_seen_sequence) == Some(false) {
            return None;
        }

        let Some(text) = read(window) else {
            if current_has_any_format() {
                self.suppressor.on_non_payload_format();
                if seq.is_some() {
                    self.last_seen_sequence = seq;
                }
            } else {
                // Layer 4: preserve suppression state during the 1000ms empty-read debounce
                // window, and do not advance `last_seen_sequence` while debouncing so the
                // next poll can re-check once the clipboard settles.
                let debouncing = self.suppressor.is_within_suppression_window(now);
                self.suppressor.on_empty_read(now);
                if !debouncing && seq.is_some() {
                    self.last_seen_sequence = seq;
                }
            }
            return None;
        };

        if seq.is_some() {
            self.last_seen_sequence = seq;
        }
        let fingerprints = ClipboardFingerprintSet::from_text(&text);
        match self
            .suppressor
            .evaluate_read_with_sequence(&fingerprints, seq, true, now)
        {
            ClipboardReadDecision::Emit => Some(text),
            ClipboardReadDecision::SuppressRemoteEcho
            | ClipboardReadDecision::SuppressUnchangedLocal => None,
        }
    }

    /// Evaluates a local RGBA image read through the privacy filter and all 4 anti-loop layers.
    pub(super) fn evaluate_image_read_at(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        raw_encoded: Option<&[u8]>,
        seq: Option<u64>,
        now: Instant,
    ) -> ClipboardReadDecision {
        if current_privacy_marked() {
            return ClipboardReadDecision::SuppressUnchangedLocal;
        }
        let Some(fingerprints) =
            ClipboardFingerprintSet::from_rgba_image(width, height, rgba, raw_encoded)
        else {
            return ClipboardReadDecision::SuppressUnchangedLocal;
        };
        let decision = self
            .suppressor
            .evaluate_read_with_sequence(&fingerprints, seq, true, now);
        if seq.is_some() {
            self.last_seen_sequence = seq;
        }
        decision
    }

    pub(super) fn suppressor(&self) -> &ClipboardSuppressor {
        &self.suppressor
    }

    pub(super) fn suppressor_mut(&mut self) -> &mut ClipboardSuppressor {
        &mut self.suppressor
    }
}

#[cfg(test)]
#[derive(Default)]
struct TestClipboardState {
    units: Vec<u16>,
    formats: Vec<String>,
    sequence: Option<u64>,
}

#[cfg(test)]
thread_local! {
    static TEST_CLIPBOARD: std::cell::RefCell<TestClipboardState> =
        const { std::cell::RefCell::new(TestClipboardState {
            units: Vec::new(),
            formats: Vec::new(),
            sequence: None,
        }) };
}

#[cfg(test)]
pub(super) fn fixture(text: &str) {
    TEST_CLIPBOARD.with(|state| {
        let mut s = state.borrow_mut();
        s.units = text.encode_utf16().chain([0]).collect();
        s.formats = vec!["CF_UNICODETEXT".to_owned()];
    });
}

#[cfg(test)]
fn fixture_with_state(text: Option<&str>, formats: &[&str], sequence: Option<u64>) {
    TEST_CLIPBOARD.with(|state| {
        let mut s = state.borrow_mut();
        s.units = match text {
            Some(t) => t.encode_utf16().chain([0]).collect(),
            None => Vec::new(),
        };
        s.formats = formats.iter().map(|f| (*f).to_owned()).collect();
        s.sequence = sequence;
    });
}

#[cfg(test)]
fn current_privacy_marked() -> bool {
    TEST_CLIPBOARD.with(|state| {
        let s = state.borrow();
        clipboard_privacy::contains_privacy_marker(s.formats.iter().map(String::as_str))
    })
}

#[cfg(test)]
fn current_sequence_number() -> Option<u64> {
    TEST_CLIPBOARD.with(|state| state.borrow().sequence)
}

#[cfg(test)]
fn current_has_any_format() -> bool {
    TEST_CLIPBOARD.with(|state| !state.borrow().formats.is_empty())
}

#[cfg(test)]
pub(super) fn read(_window: HWND) -> Option<Zeroizing<String>> {
    if current_privacy_marked() {
        return None;
    }
    TEST_CLIPBOARD.with(|state| decode(&state.borrow().units))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null_mut;

    fn dummy_hwnd() -> HWND {
        null_mut()
    }

    fn make_solid_rgba(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let pixels = (width as usize) * (height as usize);
        let mut buf = Vec::with_capacity(pixels * 4);
        for _ in 0..pixels {
            buf.extend_from_slice(&rgba);
        }
        buf
    }

    #[test]
    fn accepts_complete_bounded_unicode_only() {
        assert!(decode(&[0]).is_none());
        assert!(decode(&[0xd800, 0]).is_none());
        assert!(decode(&[b'a'.into()]).is_none());
        let mut upper_bound = vec![b'a'.into(); MAX_TEXT_UNITS + 1];
        assert!(decode(&upper_bound).is_none());
        *upper_bound.last_mut().unwrap() = 0;
        assert_eq!(decode(&upper_bound).unwrap().len(), MAX_TEXT_UNITS);
    }

    #[test]
    fn sha256_matches_fips_test_vectors() {
        let empty = clipboard_suppressor::Sha256::new().finalize();
        assert_eq!(
            empty,
            [
                0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99,
                0x6f, 0xb9, 0x24, 0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95,
                0x99, 0x1b, 0x78, 0x52, 0xb8, 0x55,
            ]
        );

        let mut h = clipboard_suppressor::Sha256::new();
        h.update(b"abc");
        assert_eq!(
            h.finalize(),
            [
                0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d,
                0xae, 0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10,
                0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
            ]
        );
    }

    #[test]
    fn privacy_marker_format_detection_covers_all_windows_markers() {
        assert!(is_privacy_marker_format(WIN_EXCLUDE_FROM_MONITOR_FORMAT));
        assert!(is_privacy_marker_format(
            WIN_CAN_INCLUDE_IN_CLIPBOARD_HISTORY_FORMAT
        ));
        assert!(is_privacy_marker_format(WIN_CLIPBOARD_VIEWER_IGNORE_FORMAT));

        // Case-insensitive and whitespace-trimmed matching.
        assert!(is_privacy_marker_format(
            "  excludeclipboardcontentfrommonitorprocessing "
        ));
        assert!(is_privacy_marker_format("CANINCLUDEINCLIPBOARDHISTORY"));
        assert!(is_privacy_marker_format("clipboard viewer ignore"));

        // Non-sensitive formats must not trigger.
        assert!(!is_privacy_marker_format("CF_UNICODETEXT"));
        assert!(!is_privacy_marker_format("HTML Format"));
        assert!(!contains_privacy_marker(["CF_UNICODETEXT", "Rich Text Format"]));
        assert!(contains_privacy_marker([
            "CF_UNICODETEXT",
            WIN_CAN_INCLUDE_IN_CLIPBOARD_HISTORY_FORMAT,
        ]));
    }

    #[test]
    fn read_and_read_guarded_refuse_sensitive_clipboard_content() {
        let now = Instant::now();
        let mut guard = ClipboardGuard::new();

        for marker in CLIPBOARD_PRIVACY_MARKER_FORMATS {
            fixture_with_state(Some("s3cr3t-passw0rd"), &["CF_UNICODETEXT", marker], Some(10));
            assert!(
                read(dummy_hwnd()).is_none(),
                "read() must block marker {marker}"
            );
            assert!(
                guard.read_guarded_at(dummy_hwnd(), now).is_none(),
                "read_guarded() must block marker {marker}"
            );
        }

        // Once the sensitive marker is gone, normal clipboard text is readable again.
        fixture_with_state(Some("public-text"), &["CF_UNICODETEXT"], Some(11));
        assert_eq!(read(dummy_hwnd()).as_deref().map(String::as_str), Some("public-text"));
        assert_eq!(
            guard
                .read_guarded_at(dummy_hwnd(), now)
                .as_deref()
                .map(String::as_str),
            Some("public-text")
        );
    }

    #[test]
    fn layer1_sequence_number_suppresses_remote_write_echoes_and_evicts_past_16() {
        let now = Instant::now();
        let mut guard = ClipboardGuard::new();

        // Remote write lands with OS sequence 100.
        guard.record_remote_write_at("hello from remote", Some(100), now);
        fixture_with_state(Some("different-text-same-seq"), &["CF_UNICODETEXT"], Some(100));
        // Layer 1 suppresses sequence 100 immediately.
        assert!(guard.read_guarded_at(dummy_hwnd(), now).is_none());

        // New local copy advances sequence to 101 -> emits.
        fixture_with_state(Some("fresh local copy"), &["CF_UNICODETEXT"], Some(101));
        assert_eq!(
            guard
                .read_guarded_at(dummy_hwnd(), now)
                .as_deref()
                .map(String::as_str),
            Some("fresh local copy")
        );

        // Polling again at unchanged sequence 101 is suppressed without re-emitting.
        assert!(guard.read_guarded_at(dummy_hwnd(), now).is_none());

        // Ring buffer capacity for sequences is 16 (and 0 is ignored).
        let mut sup = ClipboardSuppressor::default();
        sup.record_remote_write_sequence(0);
        assert!(!sup.is_remote_write_sequence(Some(0)));
        for seq in 1..=(CLIPBOARD_SEQUENCE_POOL_CAPACITY as u64 + 1) {
            sup.record_remote_write_sequence(seq);
        }
        assert!(!sup.is_remote_write_sequence(Some(1)));
        assert!(sup.is_remote_write_sequence(Some(2)));
        assert!(sup.is_remote_write_sequence(Some(
            CLIPBOARD_SEQUENCE_POOL_CAPACITY as u64 + 1
        )));
    }

    #[test]
    fn layer2_ring_buffer_capacity_32_and_ttl_and_crlf_normalization() {
        let t0 = Instant::now();
        let mut sup = ClipboardSuppressor::default();

        // CRLF normalization: remote writes LF, Windows reads CRLF -> suppressed as echo.
        sup.record_remote_text("line1\nline2", None, t0);
        assert_eq!(
            sup.evaluate_read_set(&ClipboardFingerprintSet::from_text("line1\r\nline2"), true, t0),
            ClipboardReadDecision::SuppressRemoteEcho
        );

        // Fill 32 distinct remote writes (items 0..32), then push a 33rd (item 32).
        let mut sup = ClipboardSuppressor::default();
        for i in 0..=CLIPBOARD_FINGERPRINT_POOL_CAPACITY {
            sup.record_remote_text(&format!("remote-{i}"), None, t0);
        }
        assert_eq!(sup.fingerprint_pool_len(), CLIPBOARD_FINGERPRINT_POOL_CAPACITY);

        // Item 1 (oldest retained) is still suppressed within TTL (e.g. at +30s).
        let t_within_ttl = t0 + Duration::from_secs(30);
        assert_eq!(
            sup.evaluate_read_set(&ClipboardFingerprintSet::from_text("remote-1"), true, t_within_ttl),
            ClipboardReadDecision::SuppressRemoteEcho
        );

        // Item 0 was evicted by the 33rd write, so it emits as a new local copy.
        assert_eq!(
            sup.evaluate_read_set(&ClipboardFingerprintSet::from_text("remote-0"), true, t_within_ttl),
            ClipboardReadDecision::Emit
        );

        // After TTL (60s), historical item 1 expires and emits as an intentional local re-copy.
        let t_after_ttl = t0 + CLIPBOARD_FINGERPRINT_HISTORY_TTL + Duration::from_secs(1);
        assert_eq!(
            sup.evaluate_read_set(&ClipboardFingerprintSet::from_text("remote-1"), true, t_after_ttl),
            ClipboardReadDecision::Emit
        );
    }

    #[test]
    fn layer3_perceptual_image_hash_absorbs_reencoding_and_learns_exact_digest() {
        let t0 = Instant::now();
        let mut guard = ClipboardGuard::new();
        fixture_with_state(None, &["CF_DIB"], Some(200));

        // 64x64 image with opaque region + transparent pixel whose RGB differs after GDI+ roundtrip.
        let mut remote_rgba = make_solid_rgba(64, 64, [128, 64, 200, 255]);
        // Transparent pixel with non-zero RGB (e.g. macOS preserves RGB, GDI+ zeroes it).
        remote_rgba[0..4].copy_from_slice(&[250, 120, 90, 0]);

        assert!(guard.record_remote_image_at(
            64,
            64,
            &remote_rgba,
            Some(b"original-png-bytes"),
            Some(200),
            t0
        ));

        // Re-encoded image: transparent pixel RGB zeroed + slight +2/255 color-management drift
        // (within same 0xF8 quantization bucket: 128->130, 64->66, 200->202), new OS sequence 201.
        let mut reencoded_rgba = make_solid_rgba(64, 64, [130, 66, 202, 255]);
        reencoded_rgba[0..4].copy_from_slice(&[0, 0, 0, 0]);

        assert_ne!(
            canonical_rgba_digest(64, 64, &remote_rgba),
            canonical_rgba_digest(64, 64, &reencoded_rgba)
        );
        assert_eq!(
            perceptual_image_hash(64, 64, &remote_rgba),
            perceptual_image_hash(64, 64, &reencoded_rgba)
        );

        // Within 3s perceptual window: suppressed as remote echo AND exact digest is learned.
        let t_within_perceptual = t0 + Duration::from_secs(1);
        assert_eq!(
            guard.evaluate_image_read_at(
                64,
                64,
                &reencoded_rgba,
                Some(b"reencoded-dib-bytes"),
                Some(201),
                t_within_perceptual
            ),
            ClipboardReadDecision::SuppressRemoteEcho
        );

        // After 3s perceptual window: the learned exact digest still suppresses the same re-encoded image!
        let t_after_perceptual = t0 + CLIPBOARD_PERCEPTUAL_MATCH_WINDOW + Duration::from_secs(1);
        assert_eq!(
            guard.evaluate_image_read_at(
                64,
                64,
                &reencoded_rgba,
                Some(b"reencoded-dib-bytes"),
                Some(202),
                t_after_perceptual
            ),
            ClipboardReadDecision::SuppressRemoteEcho
        );

        // A genuinely different image (different color bucket or different dimensions) emits.
        let different_rgba = make_solid_rgba(64, 64, [16, 240, 32, 255]);
        assert_eq!(
            guard.evaluate_image_read_at(
                64,
                64,
                &different_rgba,
                Some(b"new-screenshot"),
                Some(203),
                t_after_perceptual
            ),
            ClipboardReadDecision::Emit
        );

        // Invalid dimensions / buffer sizes safely return None / false.
        assert!(perceptual_image_hash(0, 16, &[]).is_none());
        assert!(perceptual_image_hash(16, 16, &[0u8; 10]).is_none());
        assert!(!guard.record_remote_image_at(4, 4, &[0u8; 8], None, None, t0));
    }

    #[test]
    fn layer4_1000ms_empty_read_debounce_preserves_then_resets_state() {
        let t0 = Instant::now();
        let mut guard = ClipboardGuard::new();

        // Remote writes "synced-text" at t0 with sequence 300.
        guard.record_remote_write_at("synced-text", Some(300), t0);

        // At t0 + 500ms (< 1000ms), clipboard transiently appears empty (no formats, seq 301).
        fixture_with_state(None, &[], Some(301));
        assert!(guard
            .read_guarded_at(dummy_hwnd(), t0 + Duration::from_millis(500))
            .is_none());
        // Suppression state must still be intact!
        assert_eq!(guard.suppressor().fingerprint_pool_len(), 1);
        assert!(guard.suppressor().is_within_suppression_window(t0 + Duration::from_millis(500)));

        // At t0 + 700ms, the remote text reappears under a new sequence 302 -> still suppressed!
        fixture_with_state(Some("synced-text"), &["CF_UNICODETEXT"], Some(302));
        assert!(guard
            .read_guarded_at(dummy_hwnd(), t0 + Duration::from_millis(700))
            .is_none());

        // At t0 + 1000ms (>= 1000ms), clipboard is genuinely emptied -> clears all suppression state.
        fixture_with_state(None, &[], Some(303));
        assert!(guard
            .read_guarded_at(dummy_hwnd(), t0 + CLIPBOARD_LOOP_SUPPRESSION_WINDOW)
            .is_none());
        assert_eq!(guard.suppressor().fingerprint_pool_len(), 0);
        assert!(guard.suppressor().last_suppressed_digest().is_none());

        // Subsequent user copy of the exact same text now emits cleanly!
        fixture_with_state(Some("synced-text"), &["CF_UNICODETEXT"], Some(304));
        assert_eq!(
            guard
                .read_guarded_at(dummy_hwnd(), t0 + Duration::from_millis(1200))
                .as_deref()
                .map(String::as_str),
            Some("synced-text")
        );
    }

    #[test]
    fn non_payload_format_preserves_remote_suppression_pool() {
        let t0 = Instant::now();
        let mut guard = ClipboardGuard::new();

        guard.record_remote_write_at("remote-text", Some(400), t0);

        // Clipboard switches to a custom non-text format (e.g. CF_HDROP) even past 1000ms.
        fixture_with_state(None, &["CF_HDROP"], Some(401));
        assert!(guard
            .read_guarded_at(dummy_hwnd(), t0 + Duration::from_secs(5))
            .is_none());

        // Remote suppression pool is preserved (not treated as an empty clipboard clear).
        assert_eq!(guard.suppressor().fingerprint_pool_len(), 1);
        fixture_with_state(Some("remote-text"), &["CF_UNICODETEXT"], Some(402));
        assert!(guard
            .read_guarded_at(dummy_hwnd(), t0 + Duration::from_secs(6))
            .is_none());
    }
}
