use piulink_client_app::{
    CompanionInventory, DisplayBounds, DisplayInfo, DisplayMode, StreamPrefs, VideoCodecPref,
};
use piulink_linux_client::{
    export_ui_bundle, fetch_companion_displays, load_prefs, load_registry,
    probe_companion_fingerprint, run_diagnostics, save_host_record, save_prefs, ClientPaths,
    MARKER_DISPLAY_INVENTORY, MARKER_FINGERPRINT,
};
use piulink_matte_ui::REQUIRED_CSS_TOKENS;
use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Duration;
use uuid::Uuid;

fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "piulink-linux-client-test-{tag}-{}",
        Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn spawn_mock_companion(fp: String, inv: CompanionInventory) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        // Handle 2 connections (one 0x02 probe, one 0x03 displays)
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut marker = [0u8; 1];
            if stream.read_exact(&mut marker).is_err() {
                continue;
            }
            match marker[0] {
                MARKER_FINGERPRINT => {
                    let _ = stream.write_all(fp.as_bytes());
                }
                MARKER_DISPLAY_INVENTORY => {
                    let body = serde_json::to_vec(&inv).unwrap();
                    let _ = stream.write_all(&(body.len() as u32).to_be_bytes());
                    let _ = stream.write_all(&body);
                }
                _ => {}
            }
            let _ = stream.flush();
        }
    });
    (port, handle)
}

#[test]
fn client_registry_prefs_and_diagnostics_roundtrip() {
    let root = temp_root("core");
    let paths = ClientPaths::resolve(Some(root.clone()));

    let saved = save_host_record(
        &paths,
        "host-uuid-1",
        "Linux-Workstation",
        "192.168.1.77",
        Some(49100),
        Some("AA:BB:CC:DD:EE:FF".to_string()),
    )
    .unwrap();
    assert_eq!(saved.http_port, 49100);
    assert_eq!(saved.https_port, 49095);

    let reg = load_registry(&paths).unwrap();
    assert_eq!(reg.len(), 1);
    assert_eq!(reg.get_by_uuid("host-uuid-1").unwrap().name, "Linux-Workstation");

    let prefs = StreamPrefs {
        width: 2560,
        height: 1440,
        fps: 120,
        bitrate_kbps: 50_000,
        codec: VideoCodecPref::Hevc,
        hdr_enabled: true,
        ..Default::default()
    };
    save_prefs(&paths, &prefs).unwrap();
    assert_eq!(load_prefs(&paths).unwrap(), prefs);

    let diag = run_diagnostics(&paths).unwrap();
    assert_eq!(diag.saved_hosts, 1);
    assert!(diag.prefs_valid);
    assert!(diag.matte_ui_css_bytes > 1000);
    assert!(diag.supported_languages >= 2);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn client_probe_and_displays_over_live_tcp_companion() {
    let fp = "AB".repeat(32);
    let inv = CompanionInventory {
        exclusive_display: false,
        supports_session_displays: false,
        supports_session_output_keys: true,
        supports_virtual_desktop_resize: false,
        supports_window_gathering: false,
        supports_display_scaling: false,
        virtual_resolutions: vec![],
        virtual_refresh_rates: vec![],
        displays: vec![DisplayInfo {
            capture_index: 0,
            device_id: "linux-x11-DP-0".to_string(),
            name: "DP-0".to_string(),
            windows_name: "DP-0".to_string(),
            session_output_key: Some("0".to_string()),
            bounds: Some(DisplayBounds {
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
            }),
            is_primary: true,
            is_virtual: false,
            width: Some(2560),
            height: Some(1440),
            refresh_rate: Some(144),
            scale_percent: None,
            scale_options: vec![],
            modes: vec![DisplayMode {
                width: 2560,
                height: 1440,
                fps: 144,
            }],
            is_selected: true,
        }],
    };

    let (port, handle) = spawn_mock_companion(fp.clone(), inv.clone());

    let probe = probe_companion_fingerprint("127.0.0.1", port, Duration::from_secs(3)).unwrap();
    assert_eq!(probe.fingerprint, fp);

    let fetched = fetch_companion_displays("127.0.0.1", port, Duration::from_secs(3)).unwrap();
    assert_eq!(fetched, inv);

    handle.join().unwrap();
}

#[test]
fn export_ui_bundle_writes_matte_glass_html_css_i18n_and_svgs() {
    let root = temp_root("ui-bundle");
    let manifest = export_ui_bundle(&root, "zh-CN", "dark").unwrap();
    assert_eq!(manifest.language, "zh-CN");
    assert_eq!(manifest.theme, "dark");
    assert!(manifest.files.contains(&"index.html".to_string()));
    assert!(manifest.files.contains(&"theme.css".to_string()));
    assert!(manifest.files.contains(&"i18n.json".to_string()));

    let css = std::fs::read_to_string(root.join("theme.css")).unwrap();
    for token in REQUIRED_CSS_TOKENS {
        assert!(css.contains(token), "missing CSS token {token}");
    }
    let html = std::fs::read_to_string(root.join("index.html")).unwrap();
    assert!(html.contains("data-theme=\"dark\""));
    assert!(html.contains("PiuLink Linux Client"));

    let i18n: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("i18n.json")).unwrap()).unwrap();
    assert_eq!(i18n["selected"]["code"], "zh-CN");
    assert!(root.join("icons").join("piulink-mark.svg").exists());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cli_binary_e2e_hosts_wake_prefs_diagnose_and_ui_export() {
    let bin = env!("CARGO_BIN_EXE_piulink-linux");
    let root = temp_root("cli-e2e");
    let ui_out = root.join("ui-out");

    // --help
    let help = Command::new(bin).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("PiuLink Linux Client"));

    // save-host
    let save = Command::new(bin)
        .args([
            "--data-dir",
            root.to_str().unwrap(),
            "save-host",
            "--uuid",
            "cli-host-1",
            "--name",
            "Ubuntu-Box",
            "--address",
            "192.168.1.88",
            "--mac",
            "11:22:33:44:55:66",
        ])
        .output()
        .unwrap();
    assert!(save.status.success(), "{}", String::from_utf8_lossy(&save.stderr));

    // hosts --json
    let hosts = Command::new(bin)
        .args(["--data-dir", root.to_str().unwrap(), "--json", "hosts"])
        .output()
        .unwrap();
    assert!(hosts.status.success());
    let hosts_json: serde_json::Value = serde_json::from_slice(&hosts.stdout).unwrap();
    assert_eq!(hosts_json.as_array().unwrap().len(), 1);
    assert_eq!(hosts_json[0]["name"], "Ubuntu-Box");

    // wake over loopback UDP
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let wol_port = sock.local_addr().unwrap().port().to_string();
    let wake = Command::new(bin)
        .args([
            "--data-dir",
            root.to_str().unwrap(),
            "wake",
            "cli-host-1",
            "--address",
            "127.0.0.1",
            "--port",
            &wol_port,
        ])
        .output()
        .unwrap();
    assert!(wake.status.success(), "{}", String::from_utf8_lossy(&wake.stderr));
    let mut pkt = [0u8; 128];
    let (n, _) = sock.recv_from(&mut pkt).unwrap();
    assert_eq!(n, 102);

    // prefs set
    let prefs = Command::new(bin)
        .args([
            "--data-dir",
            root.to_str().unwrap(),
            "prefs",
            "set",
            "--width",
            "1920",
            "--height",
            "1080",
            "--fps",
            "120",
            "--codec",
            "hevc",
        ])
        .output()
        .unwrap();
    assert!(prefs.status.success(), "{}", String::from_utf8_lossy(&prefs.stderr));

    // export-ui-bundle
    let export = Command::new(bin)
        .args([
            "--data-dir",
            root.to_str().unwrap(),
            "export-ui-bundle",
            ui_out.to_str().unwrap(),
            "--lang",
            "en-US",
        ])
        .output()
        .unwrap();
    assert!(export.status.success(), "{}", String::from_utf8_lossy(&export.stderr));
    assert!(ui_out.join("index.html").exists());

    // remove-host
    let rem = Command::new(bin)
        .args(["--data-dir", root.to_str().unwrap(), "remove-host", "cli-host-1"])
        .output()
        .unwrap();
    assert!(rem.status.success());

    // diagnose
    let diag = Command::new(bin)
        .args(["--data-dir", root.to_str().unwrap(), "diagnose"])
        .output()
        .unwrap();
    assert!(diag.status.success());
    let diag_json: serde_json::Value = serde_json::from_slice(&diag.stdout).unwrap();
    assert_eq!(diag_json["savedHosts"], 0);
    assert_eq!(diag_json["prefsValid"], true);

    let _ = std::fs::remove_dir_all(&root);
}
