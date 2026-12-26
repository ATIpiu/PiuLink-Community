//! Cross-platform pure-Rust Client App Core (shared by Windows Client & Android).

pub mod companion;
pub mod hud;
pub mod key_mapping;
pub mod prefs;
pub mod registry;
pub mod viewport;
pub mod wol;

pub use companion::{
    parse_ready_response, CompanionInventory, CompanionReady, DisplayBounds, DisplayInfo,
    DisplayMode, DisplaySelectionRequest, Resolution,
};
pub use hud::{
    append_bounded_log_line, HudMode, HudSnapshot, JointUploadSignal,
    DEFAULT_GLOBAL_LOG_MAX_BYTES, JOINT_DIAGNOSTICS_UPLOAD_PATH,
};
pub use prefs::{AudioConfigPref, FramePacingPref, StreamPrefs, VideoCodecPref};
pub use registry::{
    ComputerRecord, ComputerRegistry, ComputerState, PairState, StreamPrefsOverrides,
};
pub use viewport::{
    align_stream_dimensions, dpi_percent_from_dpi, dpi_percent_from_scale,
    AdaptiveResizeDebouncer, AutoFitTarget, CodecAlignment, DEFAULT_DISPATCH_RETRY_COOLDOWN,
    DEFAULT_MAX_ADAPTIVE_HEIGHT, DEFAULT_MAX_ADAPTIVE_WIDTH, DEFAULT_RESIZE_DEBOUNCE,
    MIN_ADAPTIVE_HEIGHT, MIN_ADAPTIVE_WIDTH,
};
pub use wol::{build_wol_packet, parse_mac_address, send_wol, DEFAULT_WOL_PORT, WOL_PACKET_LEN};

pub fn write_file_atomic(path: &std::path::Path, bytes: &[u8]) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create parent dir for {}", path.display()))?;
        }
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("piulink");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".{file_name}.{}.{}.tmp", std::process::id(), seq);
    let tmp_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => std::path::PathBuf::from(tmp_name),
    };

    let write_res = (|| -> std::io::Result<()> {
        #[cfg(unix)]
        let mut file = {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp_path)?
        };
        #[cfg(not(unix))]
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;

        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err.into());
    }

    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("piulink-client-app-{name}-{nanos}.json"))
    }

    #[test]
    fn registry_crud_state_machine_and_persistence() {
        let mut reg = ComputerRegistry::new();
        let mut pc = ComputerRecord::new("uuid-1", "Desktop-5090", "192.168.1.50");
        pc.mac_address = Some("AA:BB:CC:DD:EE:FF".into());
        reg.upsert(pc).unwrap();
        assert_eq!(reg.len(), 1);
        assert_eq!(
            reg.get_by_address("192.168.1.50").unwrap().uuid,
            "uuid-1"
        );

        // Valid transitions: Unknown -> Online -> Streaming -> Online -> Offline
        reg.transition_state("uuid-1", ComputerState::Online).unwrap();
        reg.transition_state("uuid-1", ComputerState::Streaming).unwrap();
        reg.transition_state("uuid-1", ComputerState::Online).unwrap();
        reg.transition_state("uuid-1", ComputerState::Offline).unwrap();

        // Invalid transition: Offline -> Streaming
        assert!(reg.transition_state("uuid-1", ComputerState::Streaming).is_err());

        // Persist & reload
        let path = temp_file("registry");
        reg.save_to_file(&path).unwrap();
        let reloaded = ComputerRegistry::load_from_file(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(reloaded.len(), 1);
        assert_eq!(
            reloaded.get_by_uuid("UUID-1").unwrap().state,
            ComputerState::Offline
        );

        // Remove
        let removed = reg.remove("uuid-1");
        assert!(removed.is_some());
        assert!(reg.is_empty());
    }

    #[test]
    fn wol_packet_builder_and_loopback_send() {
        let pkt = build_wol_packet("aa:bb:cc:dd:ee:ff").unwrap();
        assert_eq!(pkt.len(), WOL_PACKET_LEN);
        assert_eq!(&pkt[..6], &[0xFF; 6]);
        for i in 0..16 {
            assert_eq!(
                &pkt[6 + i * 6..12 + i * 6],
                &[0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]
            );
        }
        assert!(parse_mac_address("AA-BB-CC-DD-EE-FF").is_ok());
        assert!(parse_mac_address("AABBCCDDEEFF").is_ok());
        assert!(parse_mac_address("not-a-mac").is_err());
        // Regression test (P0-7): 12-byte multibyte UTF-8 must return Err, never panic on slice
        assert!(parse_mac_address("你好世界").is_err());
        assert!(parse_mac_address("🔥🔥🔥").is_err());

        // Real UDP loopback verification
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        let port = receiver.local_addr().unwrap().port();
        let sent = send_wol("01:23:45:67:89:AB", "127.0.0.1", port).unwrap();
        assert_eq!(sent, WOL_PACKET_LEN);

        let mut buf = [0u8; 128];
        let (n, _) = receiver.recv_from(&mut buf).unwrap();
        assert_eq!(n, WOL_PACKET_LEN);
        assert_eq!(&buf[..6], &[0xFF; 6]);
        assert_eq!(&buf[6..12], &[0x01, 0x23, 0x45, 0x67, 0x89, 0xAB]);
    }

    #[test]
    fn stream_prefs_validation_and_persistence() {
        let prefs = StreamPrefs::default();
        assert!(prefs.validate().is_ok());

        let path = temp_file("prefs");
        prefs.save_to_file(&path).unwrap();
        let loaded = StreamPrefs::load_from_file(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded, prefs);

        let bad_odd = StreamPrefs {
            width: 1921,
            ..Default::default()
        };
        assert!(bad_odd.validate().is_err());

        let bad_hdr = StreamPrefs {
            hdr_enabled: true,
            codec: VideoCodecPref::H264,
            ..Default::default()
        };
        assert!(bad_hdr.validate().is_err());
    }

    #[test]
    fn companion_contract_v1_roundtrip() {
        let contract_raw = include_str!("../../../contracts/companion-v1.json");
        let root: serde_json::Value = serde_json::from_str(contract_raw).unwrap();

        let inv: CompanionInventory =
            serde_json::from_value(root["inventory"].clone()).unwrap();
        assert!(inv.exclusive_display);
        assert_eq!(inv.displays.len(), 3);
        assert_eq!(
            inv.selected_display().unwrap().device_id,
            "33333333-3333-3333-3333-333333333333"
        );
        assert!(inv.virtual_display().unwrap().is_virtual);

        let reqs: Vec<DisplaySelectionRequest> =
            serde_json::from_value(root["selectionRequests"].clone()).unwrap();
        assert_eq!(reqs.len(), 3);

        let built = inv
            .build_selection_request(
                Some("33333333-3333-3333-3333-333333333333"),
                true,
                Some(DisplayMode {
                    width: 1920,
                    height: 1080,
                    fps: 60,
                }),
            )
            .unwrap();
        assert_eq!(built, reqs[0]);

        // Unsupported virtual mode should fail
        assert!(inv
            .build_selection_request(
                Some("33333333-3333-3333-3333-333333333333"),
                true,
                Some(DisplayMode {
                    width: 800,
                    height: 600,
                    fps: 30,
                }),
            )
            .is_err());

        let ready: CompanionReady =
            serde_json::from_value(root["ready"].clone()).unwrap();
        assert!(ready.is_ready());
    }
}
