use piulink_client_app::{
    CompanionInventory, DisplayBounds, DisplayInfo, DisplayMode, StreamPrefs, VideoCodecPref,
};
use piulink_linux_client::{
    export_ui_bundle, fetch_companion_displays, gamestream, ipc_server, load_prefs, load_registry,
    probe_companion_fingerprint, run_diagnostics, save_host_record, save_prefs, ClientPaths,
    MARKER_DISPLAY_INVENTORY, MARKER_FINGERPRINT,
};
use piulink_matte_ui::REQUIRED_CSS_TOKENS;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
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

fn http_req(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let body_bytes = body.unwrap_or("").as_bytes();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body_bytes.len()
    );
    if let Some(tok) = token {
        req.push_str(&format!("X-PiuLink-Token: {tok}\r\n"));
    }
    if body.is_some() {
        req.push_str("Content-Type: application/json\r\n");
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    stream.write_all(body_bytes).unwrap();
    stream.flush().unwrap();

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let headers = String::from_utf8_lossy(&raw[..split]);
    let status: u16 = headers
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let resp_body = String::from_utf8_lossy(&raw[split + 4..]).to_string();
    (status, resp_body)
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
    assert!(html.contains("PiuLink"));
    assert!(html.contains(r#"id="tab-local-host""#));

    let i18n: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("i18n.json")).unwrap()).unwrap();
    assert_eq!(i18n["selected"]["code"], "zh-CN");
    assert!(root.join("icons").join("piulink-mark.svg").exists());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ipc_server_enforces_token_and_handles_full_suite_roundtrip() {
    let root = temp_root("ipc");
    let paths = ClientPaths::resolve(Some(root.clone()));
    let mut server = ipc_server::start_ipc_server(paths, Some("en-US".into()), Some("dark".into()), true).unwrap();

    let acked = Arc::new(AtomicBool::new(false));
    let acked_cb = acked.clone();
    server.set_on_smoke_ack(move || {
        acked_cb.store(true, Ordering::Release);
    });

    // Unauthorized request must be rejected with 403
    let (status, _) = http_req(server.port, "GET", "/api/hosts", None, None);
    assert_eq!(status, 403);
    let (status, _) = http_req(server.port, "GET", "/", None, None);
    assert_eq!(status, 403);

    // Authorized index HTML & CSS
    let (status, html) = http_req(
        server.port,
        "GET",
        &format!("/?token={}", server.token),
        None,
        None,
    );
    assert_eq!(status, 200);
    assert!(html.contains(r#"id="tab-local-host""#));
    assert!(html.contains(r#"data-act="authorize-and-connect""#));

    let (status, css) = http_req(server.port, "GET", "/theme.css", None, None);
    assert_eq!(status, 200);
    assert!(css.contains("--glass-l1") || css.contains(".pl-shell"));

    // Save host via IPC
    let (status, body) = http_req(
        server.port,
        "POST",
        "/api/hosts/save",
        Some(&server.token),
        Some(r#"{"uuid":"ipc-host-1","name":"LabBox","address":"192.168.1.99","port":47989}"#),
    );
    assert_eq!(status, 200, "body: {body}");

    // List hosts via IPC
    let (status, body) = http_req(server.port, "GET", "/api/hosts", Some(&server.token), None);
    assert_eq!(status, 200);
    let list: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["name"], "LabBox");

    // SSH profile save & list via IPC
    let (status, _) = http_req(
        server.port,
        "POST",
        "/api/ssh/save",
        Some(&server.token),
        Some(r#"{"name":"Dev","host":"127.0.0.1","username":"alice","port":22}"#),
    );
    assert_eq!(status, 200);
    let (status, body) = http_req(server.port, "GET", "/api/ssh/list", Some(&server.token), None);
    assert_eq!(status, 200);
    let ssh_json: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(ssh_json["profiles"].as_array().unwrap().len(), 1);

    // Local host status endpoint responds cleanly
    let (status, body) = http_req(
        server.port,
        "GET",
        "/api/local-host/status",
        Some(&server.token),
        None,
    );
    assert_eq!(status, 200, "body: {body}");

    // Smoke-ack triggers callback
    let (status, _) = http_req(
        server.port,
        "POST",
        "/api/smoke-ack",
        Some(&server.token),
        Some(
            r#"{"ready":true,"title":"PiuLink","theme":"dark","language":"en-US","tabs":6,"hasAuthButton":true,"hasLocalHostPanel":true}"#,
        ),
    );
    assert_eq!(status, 200);
    assert!(acked.load(Ordering::Acquire));
    assert!(server.smoke_ack().unwrap().ready);

    server.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn gamestream_identity_and_applist_xml_parse() {
    let root = temp_root("gs");
    let id1 = gamestream::ClientIdentity::load_or_create(&root).unwrap();
    assert_eq!(id1.fingerprint.len(), 64);
    let id2 = gamestream::ClientIdentity::load_or_create(&root).unwrap();
    assert_eq!(id1.fingerprint, id2.fingerprint);

    let xml = r#"<root status_code="200"><App><ID>1001</ID><AppTitle>Desktop</AppTitle><IsHdrSupported>1</IsHdrSupported></App><App><ID>1002</ID><AppTitle>Steam</AppTitle><IsHdrSupported>0</IsHdrSupported></App></root>"#;
    let apps = gamestream::parse_app_list_xml(xml).unwrap();
    assert_eq!(apps.len(), 2);
    assert_eq!(apps[0].id, 1001);
    assert_eq!(apps[0].title, "Desktop");
    assert!(apps[0].is_hdr_supported);
    assert_eq!(apps[1].id, 1002);
    assert!(!apps[1].is_hdr_supported);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cli_and_gui_binaries_e2e() {
    let cli_bin = env!("CARGO_BIN_EXE_piulink-linux");
    let gui_bin = env!("CARGO_BIN_EXE_piulink-linux-client");
    let root = temp_root("cli-e2e");
    let ui_out = root.join("ui-out");

    // Both binaries support --help and --version
    let gui_help = Command::new(gui_bin).arg("--help").output().unwrap();
    assert!(gui_help.status.success());
    assert!(String::from_utf8_lossy(&gui_help.stdout).contains("Linux Integrated Suite"));

    let help = Command::new(cli_bin).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("PiuLink Linux Client"));

    // save-host
    let save = Command::new(cli_bin)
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
    let hosts = Command::new(cli_bin)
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
    let wake = Command::new(cli_bin)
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
    let prefs = Command::new(cli_bin)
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

    // ssh add & list
    let ssh_add = Command::new(cli_bin)
        .args([
            "--data-dir",
            root.to_str().unwrap(),
            "ssh",
            "add",
            "MyServer",
            "ubuntu",
            "192.168.1.30",
        ])
        .output()
        .unwrap();
    assert!(ssh_add.status.success(), "{}", String::from_utf8_lossy(&ssh_add.stderr));

    // export-ui-bundle
    let export = Command::new(cli_bin)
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
    let rem = Command::new(cli_bin)
        .args(["--data-dir", root.to_str().unwrap(), "remove-host", "cli-host-1"])
        .output()
        .unwrap();
    assert!(rem.status.success());

    // diagnose
    let diag = Command::new(cli_bin)
        .args(["--data-dir", root.to_str().unwrap(), "diagnose"])
        .output()
        .unwrap();
    assert!(diag.status.success());
    let diag_json: serde_json::Value = serde_json::from_slice(&diag.stdout).unwrap();
    assert_eq!(diag_json["savedHosts"], 0);
    assert_eq!(diag_json["prefsValid"], true);

    let _ = std::fs::remove_dir_all(&root);
}
