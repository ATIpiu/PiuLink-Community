#![cfg(windows)]

use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    net::TcpListener,
    path::PathBuf,
    process::{Command, Output, Stdio},
};
use uuid::Uuid;

struct UserData(PathBuf);

impl UserData {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("piulink-cli-test-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn hosts_file(&self) -> PathBuf {
        self.0
            .join("ATIPiu Labs")
            .join("PiuLink Client")
            .join("hosts.json")
    }

    fn run(&self, args: &[&str], input: Option<&[u8]>) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_piulink"));
        command
            .env("LOCALAPPDATA", &self.0)
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        if let Some(input) = input {
            child.stdin.take().unwrap().write_all(input).unwrap();
        }
        child.wait_with_output().unwrap()
    }
}

impl Drop for UserData {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn json_output(output: Output, expected: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(expected),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn saved_profiles_keep_the_legacy_json_contract_and_private_fields() {
    let local = UserData::new();
    let save = json_output(
        local.run(
            &["save-host", "客厅", "--target-stdin", "--json"],
            Some(b"192.0.2.10\r\n"),
        ),
        0,
    );
    let id = save["id"].as_str().unwrap();
    assert_eq!(
        save,
        json!({"id": id, "name": "客厅", "address": "192.0.2.10"})
    );

    let path = local.hosts_file();
    let mut existing: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    existing[0]["inviteLink"] = "synthetic-invite-must-never-be-printed".into();
    existing[0]["accessHostKey"] = "synthetic-key-must-never-be-printed".into();
    existing[0]["lastConnectedAt"] = "2026-12-02T00:00:00Z".into();
    existing[0]["recentApplications"] = json!(["Desktop"]);
    existing[0]["macAddress"] = "00:AA:BB:CC:DD:EE".into();
    fs::write(&path, serde_json::to_vec(&existing).unwrap()).unwrap();

    let configured = json_output(
        local.run(
            &[
                "configure-host",
                id,
                "--resolution",
                "1920x1080",
                "--display-id",
                "display_1",
                "--bitrate",
                "14000",
                "--json",
            ],
            None,
        ),
        0,
    );
    assert_eq!(configured["displayId"], "display_1");
    assert_eq!(configured["streamSettings"]["resolution"], "1920x1080");
    assert_eq!(configured["streamSettings"]["bitrateKbps"], 14000);
    assert_eq!(configured["streamSettings"]["autoBitrate"], false);
    assert_eq!(configured["streamSettings"]["enableYuv444"], false);
    assert!(configured.get("inviteLink").is_none());

    let hosts = json_output(local.run(&["hosts", "--json"], None), 0);
    let host = &hosts[0];
    assert_eq!(host["id"], id);
    assert_eq!(host["createdAt"], existing[0]["createdAt"]);
    assert_eq!(host["lastConnectedAt"], existing[0]["lastConnectedAt"]);
    assert_eq!(host["recentApplications"], json!(["Desktop"]));
    assert_eq!(host["macAddress"], "00:AA:BB:CC:DD:EE");
    assert!(host.get("inviteLink").is_none());
    assert!(host.get("accessHostKey").is_none());
    let stored: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(stored[0]["inviteLink"], existing[0]["inviteLink"]);
    assert_eq!(stored[0]["accessHostKey"], existing[0]["accessHostKey"]);

    let removed = json_output(local.run(&["remove-host", id, "--json"], None), 0);
    assert_eq!(removed, json!({"removed": id}));
    assert_eq!(
        json_output(local.run(&["hosts", "--json"], None), 0),
        json!([])
    );
}

#[test]
fn probe_uses_a_plain_tcp_port_and_reports_refusals_as_exit_two() {
    let local = UserData::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let body = r#"<root status_code="200"><uniqueid>probe-test</uniqueid></root>"#;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        }
    });
    let connected = json_output(local.run(&["probe", &address, "--json"], None), 0);
    assert_eq!(connected["isReachable"], true);
    assert!(connected["latency"].as_str().unwrap().starts_with("00:00:"));
    assert!(connected["error"].is_null());
    server.join().unwrap();

    let refused = json_output(local.run(&["probe", &address, "--json"], None), 2);
    assert_eq!(refused["isReachable"], false);
    assert!(refused["latency"].is_null());
    assert!(refused["detail"].as_str().unwrap().contains(&address));
}

#[test]
fn diagnose_returns_app_only_json_and_upload_requires_confirmation() {
    let local = UserData::new();
    let _ = json_output(
        local.run(
            &["save-host", "MySecretHomePC", "--target-stdin", "--json"],
            Some(b"192.168.55.99\r\n"),
        ),
        0,
    );

    let log_dir = local.0.join("ATIPiu Labs").join("PiuLink Client").join("logs");
    fs::create_dir_all(&log_dir).unwrap();
    fs::write(
        log_dir.join("piulink-client-20261205-rust-00.jsonl"),
        "{\"ts\":\"2026-12-05T10:00:00Z\",\"level\":\"INFO\",\"event\":\"app.start\",\"module\":\"native-client\"}\r\n",
    )
    .unwrap();

    let diag_out = local.run(&["diagnose", "--json"], None);
    let diag = json_output(diag_out, 0);
    assert_eq!(diag["scope"], "app-only");
    assert_eq!(diag["savedHostCount"], 1);
    let rendered = serde_json::to_string(&diag).unwrap();
    assert!(!rendered.contains("MySecretHomePC"));
    assert!(!rendered.contains("192.168.55.99"));
    assert!(!diag["recentEvents"].as_array().unwrap().is_empty());

    let dry_run = json_output(
        local.run(
            &[
                "upload-logs",
                "--dry-run",
                "--json",
                "--description",
                "error connecting 192.168.55.99",
            ],
            None,
        ),
        0,
    );
    assert_eq!(dry_run["dryRun"], true);
    assert_eq!(dry_run["scope"], "app-only");
    let desc = dry_run["payload"]["description"].as_str().unwrap();
    assert!(!desc.contains("192.168.55.99"));
    assert!(desc.contains("[ip]"));

    let combined = json_output(local.run(&["diagnose", "--json", "--dry-run", "--description", "password: demo-value"], None), 0);
    assert_eq!(combined["report"]["savedHostCount"], 1);
    assert_eq!(combined["dryRun"], true);
    assert!(!combined.to_string().contains("demo-value"));

    let upload_refused = local.run(
        &["upload-logs", "--json", "--description", "error connecting 192.168.55.99"],
        None,
    );
    assert_eq!(upload_refused.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&upload_refused.stderr);
    assert!(stderr.contains("User confirmation required"));
    assert!(!stderr.contains("192.168.55.99"));
    assert!(stderr.contains("[ip]"));
}

#[test]
fn usage_errors_preserve_exit_code_and_json_contract() {
    let local = UserData::new();
    for args in [
        &["probe", "localhost:0", "--json"][..],
        &["--json", "prefs", "show", "missing-host-fixture"][..],
        &["wake", "--json"][..],
    ] {
        let value = json_output(local.run(args, None), 64);
        assert!(value["error"].as_str().is_some_and(|text| !text.is_empty()));
    }
}

#[test]
fn invalid_usage_writes_only_to_stderr() {
    let local = UserData::new();
    let cases: &[(&[&str], Option<&[u8]>)] = &[
        (&["--unknown-flag", "hosts"], None),
        (&["probe", "localhost:0"], None),
        (&["pair", "localhost"], None),
        (&["wake", "localhost", "invalid"], None),
    ];
    for &(args, input) in cases {
        let result = local.run(args, input);
        assert_eq!(result.status.code(), Some(64), "{args:?}");
        assert!(result.stdout.is_empty());
        assert!(!result.stderr.is_empty());
    }
}

#[test]
fn client_package_wxs_hardens_custom_actions_and_firewall_scope() {
    use base64::Engine as _;
    let wxs_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../installers/PiuLink.Client.Setup/Package.wxs");
    let wxs = fs::read_to_string(&wxs_path).expect("read Client Package.wxs");

    // Extract and strictly validate EVERY -EncodedCommand payload in Package.wxs.
    let enc_flag = "-EncodedCommand ";
    let mut encoded_cmds = Vec::new();
    let mut scan = wxs.as_str();
    while let Some(pos) = scan.find(enc_flag) {
        let rest = &scan[pos + enc_flag.len()..];
        let b64 = rest
            .split(&['"', ' ', '\r', '\n', '\t'][..])
            .next()
            .expect("base64 payload");
        assert!(!b64.is_empty(), "empty -EncodedCommand payload");
        assert_eq!(b64.len() % 4, 0, "Base64 payload length must be multiple of 4: len={}", b64.len());
        let raw_bytes = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .expect("valid Base64 for -EncodedCommand");
        assert_eq!(raw_bytes.len() % 2, 0, "UTF-16LE payload must have even byte count");
        let code_units: Vec<u16> = raw_bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let decoded_ps = String::from_utf16(&code_units).expect("valid UTF-16LE script");
        assert!(
            decoded_ps.contains("[Environment]::CurrentDirectory"),
            "EncodedCommand script must derive path from [Environment]::CurrentDirectory"
        );
        encoded_cmds.push((b64, decoded_ps));
        scan = rest;
    }
    assert_eq!(encoded_cmds.len(), 2, "expected 2 -EncodedCommand custom actions in Package.wxs");

    for action_id in [
        "StopPiuLinkClientBeforeInstall",
        "StopPiuLinkClientOnUninstall",
    ] {
        let marker = format!("Id=\"{action_id}\"");
        let start = wxs
            .find(&marker)
            .unwrap_or_else(|| panic!("missing {action_id}"));
        let end = wxs[start..]
            .find("/>")
            .map(|rel| start + rel + 2)
            .expect("closing tag");
        let tag = &wxs[start..end];
        assert!(
            tag.contains("Directory=\"INSTALLFOLDER\""),
            "{action_id} must run with WorkingDirectory=INSTALLFOLDER"
        );
        assert!(
            !tag.contains("[INSTALLFOLDER]"),
            "{action_id} must not interpolate [INSTALLFOLDER] on command line"
        );
        assert!(
            !tag.to_ascii_lowercase().contains("cmd.exe"),
            "{action_id} must not invoke cmd.exe (avoids %VAR% expansion)"
        );
        let enc_start = tag
            .find(enc_flag)
            .unwrap_or_else(|| panic!("{action_id} must use -EncodedCommand"))
            + enc_flag.len();
        let b64 = tag[enc_start..]
            .split(&['"', ' '][..])
            .next()
            .expect("base64 payload");

        // Verify PowerShell AST parses cleanly and executes safely in a path with ', $, &, spaces, and %TEMP%.
        let probe_root = UserData::new();
        let weird_dir = probe_root.0.join("O'Brien $evil & %TEMP% dir");
        fs::create_dir_all(&weird_dir).unwrap();
        let probe_script = format!(
            "$ErrorActionPreference = 'Stop'; \
             $err = $null; \
             $ps = [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String('{b64}')); \
             $null = [System.Management.Automation.Language.Parser]::ParseInput($ps, [ref]$null, [ref]$err); \
             if ($err.Count -ne 0) {{ throw \"AST errors: $($err.Count)\" }}; \
             if ([Environment]::CurrentDirectory -notlike '*%TEMP%*') {{ throw 'CurrentDirectory lost literal %TEMP%' }}; \
             & ([ScriptBlock]::Create($ps))"
        );
        let out = Command::new("powershell.exe")
            .current_dir(&weird_dir)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &probe_script,
            ])
            .output()
            .expect("run powershell AST/injection probe");
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{action_id} PowerShell probe failed: status={:?} stdout={} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    assert!(
        wxs.contains("<Custom Action=\"SecureClientInstallFolder\" After=\"CreateFolders\""),
        "SecureClientInstallFolder must run After=\"CreateFolders\""
    );
    assert!(
        !wxs.contains("NativeClientFileTransferTcp\" Name=\"PiuLink native file transfer\"\n                Program=\"[INSTALLFOLDER]PiuLink.Client.Rust.exe\" Port=\"48012-48013\" Protocol=\"tcp\" Profile=\"all\"")
            && !wxs.contains("Profile=\"all\""),
        "Client firewall exception must not open Profile=\"all\""
    );
    assert!(
        wxs.contains("NativeClientFileTransferTcpPrivate")
            && wxs.contains("Profile=\"private\"")
            && wxs.contains("NativeClientFileTransferTcpDomain")
            && wxs.contains("Profile=\"domain\""),
        "Client file transfer firewall rules must be scoped to private and domain profiles"
    );

    let mut firewall_names = Vec::new();
    let mut fw_scan = wxs.as_str();
    while let Some(pos) = fw_scan.find("<firewall:FirewallException ") {
        let rest = &fw_scan[pos..];
        let end = rest.find("/>").expect("firewall exception tag must close");
        let tag = &rest[..end];
        let name_start = tag.find("Name=\"").expect("firewall exception Name attribute") + 6;
        let name_end = tag[name_start..]
            .find('"')
            .expect("firewall exception Name closing quote")
            + name_start;
        firewall_names.push(tag[name_start..name_end].to_string());
        fw_scan = &rest[end + 2..];
    }
    assert_eq!(
        firewall_names.len(),
        6,
        "expected six client firewall rules (file transfer TCP + P2P UDP across Private/Domain/Public)"
    );
    let unique_names: std::collections::HashSet<&str> =
        firewall_names.iter().map(String::as_str).collect();
    assert_eq!(
        unique_names.len(),
        firewall_names.len(),
        "Firewall rules must not share a Name (Windows Firewall keeps only one)"
    );
}
