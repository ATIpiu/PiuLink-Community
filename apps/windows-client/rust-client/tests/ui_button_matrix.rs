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

struct IsolatedCliEnv(PathBuf);

impl IsolatedCliEnv {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("piulink-matrix-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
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

impl Drop for IsolatedCliEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn matte_ui_all_12_locales_and_shared_assets_are_complete() {
    let langs = piulink_matte_ui::i18n::supported_languages();
    assert_eq!(langs.len(), 12, "expected 12 supported locales in piulink-matte-ui");

    let keys = [
        "app.name",
        "action.connect",
        "action.disconnect",
        "action.cancel",
        "action.save",
        "action.close",
        "action.copy",
        "action.refresh",
        "action.add_device",
        "nav.devices",
        "nav.settings",
        "nav.about",
        "status.online",
        "status.offline",
        "status.connecting",
        "theme.system",
        "theme.light",
        "theme.dark",
        "host.title",
        "host.invite_qr",
    ];

    for spec in langs {
        let resolved = piulink_matte_ui::i18n::resolve_language(&spec.code);
        assert_eq!(resolved.code, spec.code);
        assert_eq!(
            piulink_matte_ui::i18n::resolve_language(&spec.windows).code,
            spec.code
        );
        let tr = piulink_matte_ui::i18n::Translator::new(&spec.code);
        for key in keys {
            let translated = tr.t(key);
            assert!(
                !translated.trim().is_empty(),
                "empty translation for locale={} key={}",
                spec.code,
                key
            );
            assert_ne!(
                translated, key,
                "untranslated fallback key for locale={} key={}",
                spec.code, key
            );
        }
    }

    // Fallback & script aliases
    assert_eq!(piulink_matte_ui::i18n::resolve_language("zh-HK").code, "zh-TW");
    assert_eq!(piulink_matte_ui::i18n::resolve_language("en-GB").code, "en-US");
    assert_eq!(piulink_matte_ui::i18n::resolve_language("system").code, "en-US");

    // Theme CSS & all 48 SVG icons
    assert!(!piulink_matte_ui::theme::PIULINK_THEME_CSS.trim().is_empty());
    assert!(piulink_matte_ui::theme::PIULINK_THEME_CSS.contains(".p-hero-card"));
    assert!(!piulink_matte_ui::icons::ALL_ICONS.is_empty());
    for &kind in piulink_matte_ui::icons::ALL_ICONS {
        let svg = piulink_matte_ui::icons::icon_inner_svg(kind, false);
        assert!(!svg.trim().is_empty(), "empty SVG for icon {kind:?}");
    }
}

#[test]
fn cli_help_hosts_probe_diagnose_wake_and_invalid_args_matrix() {
    let env = IsolatedCliEnv::new();

    // 1. Help variants
    for args in [&[][..], &["--help"], &["-h"], &["help"]] {
        let out = env.run(args, None);
        assert_eq!(out.status.code(), Some(0), "args={args:?}");
        assert!(out.stderr.is_empty(), "args={args:?}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("PiuLink Client CLI for Windows"));
        assert!(stdout.contains("piulink hosts"));
        assert!(stdout.contains("piulink probe"));
        assert!(stdout.contains("piulink diagnose"));
        assert!(stdout.contains("piulink wake"));
    }

    // 2. Empty hosts (plain & json)
    let hosts_plain = env.run(&["hosts"], None);
    assert_eq!(hosts_plain.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&hosts_plain.stdout).contains("No saved Hosts."));

    let hosts_json = env.run(&["hosts", "--json"], None);
    let prefixed = env.run(&["--json", "hosts"], None);
    assert_eq!(prefixed.status.code(), Some(0));
    assert_eq!(serde_json::from_slice::<Value>(&prefixed.stdout).unwrap(),
               serde_json::from_slice::<Value>(&hosts_json.stdout).unwrap());
    assert_eq!(hosts_json.status.code(), Some(0));
    assert_eq!(serde_json::from_slice::<Value>(&hosts_json.stdout).unwrap(), json!([]));

    // 3. Save -> Configure -> List -> Remove round-trip
    let saved = env.run(&["save-host", "OfficePC", "--target-stdin", "--json"], Some(b"192.0.2.10\r\n"));
    assert_eq!(saved.status.code(), Some(0));
    let saved_json: Value = serde_json::from_slice(&saved.stdout).unwrap();
    let id = saved_json["id"].as_str().unwrap().to_string();
    assert_eq!(saved_json["name"], "OfficePC");

    let cfg = env.run(
        &[
            "configure-host",
            &id,
            "--resolution",
            "2560x1440",
            "--fps",
            "120",
            "--bitrate",
            "25000",
            "--display-mode",
            "borderless",
            "--auto-bitrate",
            "quality",
            "--json",
        ],
        None,
    );
    assert_eq!(cfg.status.code(), Some(0));
    let cfg_json: Value = serde_json::from_slice(&cfg.stdout).unwrap();
    assert_eq!(cfg_json["streamSettings"]["resolution"], "2560x1440");
    assert_eq!(cfg_json["streamSettings"]["framesPerSecond"], 120);
    assert_eq!(cfg_json["streamSettings"]["bitrateKbps"], 25000);
    assert_eq!(cfg_json["streamSettings"]["displayMode"], "borderless");
    assert_eq!(cfg_json["streamSettings"]["autoBitrate"], true);
    assert_eq!(cfg_json["streamSettings"]["autoBitratePreference"], "quality");

    // 4. Probe reachable & refused (plain + json)
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || {
        use std::io::Read;
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let body = r#"<root status_code="200"><uniqueid>matrix-probe</uniqueid></root>"#;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        }
    });
    let probe_ok = env.run(&["probe", &addr, "--json"], None);
    assert_eq!(probe_ok.status.code(), Some(0));
    let probe_ok_json: Value = serde_json::from_slice(&probe_ok.stdout).unwrap();
    assert_eq!(probe_ok_json["isReachable"], true);
    server.join().unwrap();

    let probe_fail = env.run(&["probe", &addr], None);
    assert_eq!(probe_fail.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&probe_fail.stdout).contains(&addr));

    // 5. Diagnose plain & json
    let diag_plain = env.run(&["diagnose"], None);
    assert_eq!(diag_plain.status.code(), Some(0));
    assert!(!diag_plain.stdout.is_empty());

    let diag_json = env.run(&["diagnose", "--json"], None);
    assert_eq!(diag_json.status.code(), Some(0));
    let diag_val: Value = serde_json::from_slice(&diag_json.stdout).unwrap();
    assert_eq!(diag_val["scope"], "app-only");
    assert_eq!(diag_val["savedHostCount"], 1);

    // 6. Wake-on-LAN with explicit valid MAC -> sends UDP magic packet and exits 0
    let wake_ok = env.run(&["wake", "127.0.0.1", "00:11:22:33:44:55"], None);
    assert_eq!(
        wake_ok.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&wake_ok.stderr)
    );
    assert!(String::from_utf8_lossy(&wake_ok.stdout).contains("Wake-on-LAN packet sent."));

    // 7. Remove host
    let rm = env.run(&["remove-host", &id, "--json"], None);
    assert_eq!(rm.status.code(), Some(0));

    // 8. Usage errors are JSON on stdout when requested, otherwise text on stderr.
    for bad_args in [
        &["unknown-subcommand"][..],
        &["probe", "127.0.0.1:0", "--json"],
        &["wake", "127.0.0.1", "not-a-mac"],
        &["stream", "127.0.0.1", "--bad-app"],
        &["remove-host", "not-a-uuid", "--json"],
    ] {
        let out = env.run(bad_args, None);
        assert_eq!(out.status.code(), Some(64), "bad_args={bad_args:?}");
        if bad_args.contains(&"--json") {
            let error: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert!(error["error"].as_str().is_some_and(|s| !s.is_empty()));
            assert!(out.stderr.is_empty());
        } else {
            assert!(out.stdout.is_empty(), "bad_args={bad_args:?}");
            assert!(!out.stderr.is_empty(), "bad_args={bad_args:?}");
        }
    }
}
