//! Exhaustive Feature-by-Feature & Button-by-Button E2E Test Matrix for
//! `piulink-host-app.exe` (LocalAccess Named Pipe + Companion TCP + Tray/Status + MSI flags)
//! and `piulink-host.exe` (all CLI subcommands).

#![cfg(windows)]

use piulink_host_core::access_authority::{DeviceAccessAuthority, DeviceOutcome};
use piulink_host_core::companion::{enumerate_displays, DisplayInventoryResponse};
use piulink_host_core::config::DEFAULT_HTTP_PORT;
use piulink_host_core::local_access::{LocalAccessClient, WireReply, WireRequest};
use piulink_host_core::official_links::VIRTUAL_DISPLAY_DRIVER_RELEASES;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use uuid::Uuid;

fn host_app_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_piulink-host-app"))
}

fn host_cli_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_piulink-host"))
}

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "piulink-host-e2e-{tag}-{}",
        Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn pick_free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

struct HostGuard {
    child: Child,
    pipe_name: String,
}

impl HostGuard {
    fn spawn(pipe_name: &str, data_dir: &Path, companion_port: u16, silent: bool) -> Self {
        let mut cmd = Command::new(host_app_bin());
        if silent {
            cmd.arg("--silent");
        }
        cmd.arg("--pipe-name")
            .arg(pipe_name)
            .arg("--data-dir")
            .arg(data_dir)
            .arg("--companion-port")
            .arg(companion_port.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = cmd.spawn().expect("spawn piulink-host-app.exe");
        let guard = Self {
            child,
            pipe_name: pipe_name.to_string(),
        };
        guard.wait_ready();
        guard
    }

    fn wait_ready(&self) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if let Ok(reply) =
                LocalAccessClient::send(&self.pipe_name, &WireRequest::simple("status"), 500)
            {
                if reply.state.is_some() {
                    return;
                }
            }
            assert!(
                Instant::now() < deadline,
                "Timed out waiting for host pipe {}",
                self.pipe_name
            );
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    fn shutdown_via_exit_flag(mut self) {
        let out = Command::new(host_app_bin())
            .args(["--exit", "--pipe-name", &self.pipe_name])
            .output()
            .expect("run --exit");
        assert!(
            out.status.success(),
            "--exit failed: stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.child.try_wait().expect("try_wait host child") {
                assert!(status.success(), "host exited with non-zero status: {status}");
                return;
            }
            assert!(Instant::now() < deadline, "Timed out waiting for host exit");
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

impl Drop for HostGuard {
    fn drop(&mut self) {
        let _ = LocalAccessClient::send(&self.pipe_name, &WireRequest::simple("exit"), 500);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn send_ok(pipe: &str, req: WireRequest) -> WireReply {
    let reply = LocalAccessClient::send(pipe, &req, 4000)
        .unwrap_or_else(|e| panic!("pipe send({}) failed: {e}", req.command));
    assert_eq!(reply.version, 1);
    assert!(
        reply.error.is_none(),
        "command '{}' returned unexpected error: {:?}",
        req.command,
        reply.error
    );
    assert!(
        reply.state.is_some(),
        "command '{}' returned empty state",
        req.command
    );
    reply
}

fn send_err(pipe: &str, req: WireRequest) -> String {
    let reply = LocalAccessClient::send(pipe, &req, 4000)
        .unwrap_or_else(|e| panic!("pipe send({}) failed: {e}", req.command));
    assert_eq!(reply.version, 1);
    reply
        .error
        .unwrap_or_else(|| panic!("expected error for command '{}', got Ok", req.command))
}

#[test]
fn e2e_local_access_every_command_and_button_matrix() {
    let data_dir = temp_data_dir("matrix");
    let pipe = format!("ATIPiuLabs.PiuLink.Host.E2E.{}", std::process::id());
    let comp_port = pick_free_port();

    let host = HostGuard::spawn(&pipe, &data_dir, comp_port, true);

    // 1. status
    let st = send_ok(&pipe, WireRequest::simple("status")).state.unwrap();
    assert!(st.ready);
    assert!(!st.enabled);
    assert_eq!(st.host_port, DEFAULT_HTTP_PORT);
    assert!(st.companion_listening);
    let host_fp = st.host_fingerprint.clone().unwrap();
    assert_eq!(host_fp.len(), 64);

    // 2. language + setLanguage
    let lang = send_ok(&pipe, WireRequest::simple("language"))
        .state
        .unwrap()
        .languages
        .unwrap();
    assert_eq!(lang.selected, "system");
    assert!(lang.options.len() >= 3);

    let mut req = WireRequest::simple("setLanguage");
    req.language_code = Some("en-US".into());
    assert_eq!(
        send_ok(&pipe, req).state.unwrap().languages.unwrap().selected,
        "en-US"
    );

    let mut bad_lang = WireRequest::simple("setLanguage");
    bad_lang.language_code = Some("xx-INVALID".into());
    assert!(!send_err(&pipe, bad_lang).is_empty());

    // 3. setPassword + revealPassword + password gating + clearPassword
    let mut set_pwd = WireRequest::simple("setPassword");
    set_pwd.new_password = Some("PiuLinkSecret99".into());
    let st = send_ok(&pipe, set_pwd).state.unwrap();
    assert!(st.has_password);

    // Verify plaintext password is NEVER written to device-access.json on disk
    let disk_auth = std::fs::read_to_string(data_dir.join("device-access.json")).unwrap();
    assert!(!disk_auth.contains("PiuLinkSecret99"));
    assert!(!disk_auth.contains("passwordPlainCached"));

    // revealPassword with wrong password must fail
    let mut rev_bad = WireRequest::simple("revealPassword");
    rev_bad.password = Some("WrongPassword99".into());
    assert!(!send_err(&pipe, rev_bad).is_empty());

    // revealPassword with valid password returns in-memory session password
    let mut rev_ok = WireRequest::simple("revealPassword");
    rev_ok.password = Some("PiuLinkSecret99".into());
    let revealed = send_ok(&pipe, rev_ok).state.unwrap();
    assert_eq!(
        revealed.current_password.as_deref(),
        Some("PiuLinkSecret99")
    );

    // Protected setPublic with wrong password must fail when password is set
    let mut pub_bad_pwd = WireRequest::simple("setPublic");
    pub_bad_pwd.public_enabled = Some(true);
    pub_bad_pwd.password = Some("WrongPassword99".into());
    assert!(!send_err(&pipe, pub_bad_pwd).is_empty());

    // Protected setPublic with correct password succeeds
    let mut pub_ok = WireRequest::simple("setPublic");
    pub_ok.public_enabled = Some(true);
    pub_ok.password = Some("PiuLinkSecret99".into());
    assert!(send_ok(&pipe, pub_ok).state.unwrap().public_enabled);

    // 4. Devices lifecycle (register -> trust -> revoke -> remove) with password enforcement
    let dev_fp = "A1B2C3D4".repeat(8);
    let mut reg = WireRequest::simple("registerDevice");
    reg.device_fingerprint = Some(dev_fp.clone());
    reg.name = Some("Test Tablet".into());
    reg.device_trusted = Some(false);
    let reg_st = send_ok(&pipe, reg).state.unwrap();
    assert_eq!(reg_st.device_outcome, Some(DeviceOutcome::Changed));
    assert_eq!(reg_st.devices.as_ref().unwrap().len(), 1);
    assert!(!reg_st.devices.as_ref().unwrap()[0].trusted);

    // trustDevice without password -> error
    let mut trust_no_pwd = WireRequest::simple("trustDevice");
    trust_no_pwd.device_fingerprint = Some(dev_fp.clone());
    assert!(!send_err(&pipe, trust_no_pwd).is_empty());

    // trustDevice with password -> trusted = true
    let mut trust_ok = WireRequest::simple("trustDevice");
    trust_ok.device_fingerprint = Some(dev_fp.clone());
    trust_ok.password = Some("PiuLinkSecret99".into());
    let trust_st = send_ok(&pipe, trust_ok).state.unwrap();
    assert_eq!(trust_st.device_outcome, Some(DeviceOutcome::Changed));
    assert!(trust_st.devices.as_ref().unwrap()[0].trusted);

    // revokeDeviceTrust -> trusted = false
    let mut revoke = WireRequest::simple("revokeDeviceTrust");
    revoke.device_fingerprint = Some(dev_fp.clone());
    revoke.password = Some("PiuLinkSecret99".into());
    let rev_st = send_ok(&pipe, revoke).state.unwrap();
    assert_eq!(rev_st.device_outcome, Some(DeviceOutcome::Changed));
    assert!(!rev_st.devices.as_ref().unwrap()[0].trusted);

    // removeDevice -> list empty
    let mut rem = WireRequest::simple("removeDevice");
    rem.device_fingerprint = Some(dev_fp.clone());
    rem.password = Some("PiuLinkSecret99".into());
    let rem_st = send_ok(&pipe, rem).state.unwrap();
    assert_eq!(rem_st.device_outcome, Some(DeviceOutcome::Changed));
    assert!(rem_st.devices.as_ref().unwrap().is_empty());

    // Clear password with wrong password -> error
    let mut clear_bad = WireRequest::simple("clearPassword");
    clear_bad.password = Some("WrongPassword".into());
    assert!(!send_err(&pipe, clear_bad).is_empty());

    // Clear password with no password -> error (no None bypass!)
    assert!(!send_err(&pipe, WireRequest::simple("clearPassword")).is_empty());

    // Clear password with correct password -> has_password = false
    let mut clear_ok = WireRequest::simple("clearPassword");
    clear_ok.password = Some("PiuLinkSecret99".into());
    assert!(!send_ok(&pipe, clear_ok).state.unwrap().has_password);
    // revealPassword when no password is configured -> error
    assert!(!send_err(&pipe, WireRequest::simple("revealPassword")).is_empty());

    // 5. Invite lifecycle: requires host password first, then enable -> rotate -> disable
    assert!(!send_err(&pipe, WireRequest::simple("enableInvite")).is_empty());
    let mut re_pwd = WireRequest::simple("setPassword");
    re_pwd.new_password = Some("PiuLinkSecret99".into());
    let re_pwd_st = send_ok(&pipe, re_pwd).state.unwrap();
    assert!(re_pwd_st.has_password);
    let presentations_before_enable = re_pwd_st.invitation_presentations;

    let inv1 = send_ok(&pipe, WireRequest::simple("enableInvite"))
        .state
        .unwrap();
    assert!(inv1.enabled);
    let link1 = inv1.link.clone().unwrap();
    assert!(link1.starts_with("https://47.93.41.226:8443/piulink/join#"));
    assert!(inv1.invitation_presentations >= presentations_before_enable.max(1));

    let inv2 = send_ok(&pipe, WireRequest::simple("rotateInvite"))
        .state
        .unwrap();
    assert!(inv2.enabled);
    let link2 = inv2.link.clone().unwrap();
    assert_ne!(link1, link2);
    assert_eq!(inv2.invitation_presentations, inv1.invitation_presentations + 1);

    let inv3 = send_ok(&pipe, WireRequest::simple("disableInvite"))
        .state
        .unwrap();
    assert!(!inv3.enabled);
    assert!(inv3.link.is_none());

    // 6. Approval lifecycle: create -> reject -> create -> approve
    let mut create_app = WireRequest::simple("createApproval");
    create_app.approval_label = Some("MacBook Pro".into());
    let app1 = send_ok(&pipe, create_app).state.unwrap().approval.unwrap();
    assert_eq!(app1.label, "MacBook Pro");

    let mut rej = WireRequest::simple("rejectApproval");
    rej.approval = Some(app1.id.to_string());
    assert!(send_ok(&pipe, rej).state.unwrap().approval.is_none());

    let mut create_app2 = WireRequest::simple("createApproval");
    create_app2.approval_label = Some("Android Tablet".into());
    let app2 = send_ok(&pipe, create_app2).state.unwrap().approval.unwrap();

    let mut approve = WireRequest::simple("approve");
    approve.approval = Some(app2.id.to_string());
    assert!(send_ok(&pipe, approve).state.unwrap().approval.is_none());

    // 7. setHostPort (custom, invalid, reset to default)
    let mut set_port = WireRequest::simple("setHostPort");
    set_port.host_port = Some(49123);
    assert_eq!(send_ok(&pipe, set_port).state.unwrap().host_port, 49123);

    let mut bad_port = WireRequest::simple("setHostPort");
    bad_port.host_port = Some(80);
    assert!(!send_err(&pipe, bad_port).is_empty());

    let mut reset_port = WireRequest::simple("setHostPort");
    reset_port.host_port = Some(0);
    assert_eq!(
        send_ok(&pipe, reset_port).state.unwrap().host_port,
        DEFAULT_HTTP_PORT
    );

    // 8. setHostPref: ALL 7 Host Settings toggles
    for (pref_name, val) in [
        ("autoStart", false),
        ("silentStart", true),
        ("recoverWindows", false),
        ("sessionGuardian", false),
        ("autoUnlockEnabled", false),
        ("exclusiveDisplay", true),
        ("smartDisplay", true),
    ] {
        let mut r = WireRequest::simple("setHostPref");
        r.pref_name = Some(pref_name.into());
        r.pref_value = Some(val);
        let s = send_ok(&pipe, r).state.unwrap();
        match pref_name {
            "autoStart" => assert!(!s.auto_start),
            "silentStart" => assert!(s.silent_start),
            "recoverWindows" => assert!(!s.recover_windows),
            "sessionGuardian" => assert!(!s.session_guardian),
            "autoUnlockEnabled" => assert!(!s.auto_unlock_enabled),
            // exclusiveDisplay persists user preference without faking driver active state
            "exclusiveDisplay" => assert!(!s.vdd_status.is_empty()),
            // smartDisplay must not blindly overwrite recoverWindows
            "smartDisplay" => {
                assert!(s.smart_display);
                assert!(!s.recover_windows);
            }
            _ => unreachable!(),
        }
    }
    let mut bad_pref = WireRequest::simple("setHostPref");
    bad_pref.pref_name = Some("nonExistentPref".into());
    bad_pref.pref_value = Some(true);
    assert!(!send_err(&pipe, bad_pref).is_empty());

    // 9. hostAction: EVERY SINGLE Host Settings button action
    let initial_vdev = send_ok(&pipe, WireRequest::simple("virtualDevices"))
        .virtual_devices
        .unwrap();
    let initial_status = send_ok(&pipe, WireRequest::simple("status")).state.unwrap();

    for action in [
        "refreshStatus",
        "repairDesktop",
        "recoverWindows",
        "endStream",
        "disconnectStream",
        "createVdd",
        "disableVdd",
        "wingetVdd",
        "openVddReleases",
        "installMic",
        "openSoundSettings",
        "enableSsh",
        "disableSsh",
        "openWebAccess",
        "openSendFiles",
        "openInbox",
        "openHostLogs",
        "openHostConsole",
    ] {
        let mut r = WireRequest::simple("hostAction");
        r.action_name = Some(action.into());
        if matches!(
            action,
            "disableVdd"
                | "wingetVdd"
                | "installMic"
                | "openSoundSettings"
                | "enableSsh"
                | "disableSsh"
                | "openWebAccess"
        ) {
            let err = send_err(&pipe, r);
            assert!(
                !err.is_empty(),
                "expected honest error for '{action}' when allow_shell_launch=false"
            );
            continue;
        }
        let rep = send_ok(&pipe, r);
        let st = rep.state.as_ref().unwrap();
        let msg = rep.action_message.as_deref().unwrap_or("");
        match action {
            // Honest OS status reporting: never fake Active/Installed/Running overrides!
            "createVdd" => {
                assert_eq!(st.vdd_enabled, initial_vdev.vdd_enabled);
                assert_eq!(st.vdd_installed, initial_vdev.vdd_installed);
                assert!(!msg.is_empty());
            }
            "openVddReleases" => {
                assert_eq!(msg, VIRTUAL_DISPLAY_DRIVER_RELEASES);
            }
            "openHostLogs" => assert!(data_dir.join("logs").is_dir()),
            _ => assert!(!msg.is_empty()),
        }
    }
    let mut bad_action = WireRequest::simple("hostAction");
    bad_action.action_name = Some("unknownAction".into());
    assert!(!send_err(&pipe, bad_action).is_empty());

    // 10. Companion TCP port: marker 2 (fingerprint) & marker 3 (display inventory)
    {
        let mut s2 = TcpStream::connect(("127.0.0.1", comp_port)).unwrap();
        s2.write_all(&[2]).unwrap();
        let mut fp_buf = [0u8; 64];
        s2.read_exact(&mut fp_buf).unwrap();
        assert_eq!(std::str::from_utf8(&fp_buf).unwrap(), host_fp);

        let mut s3 = TcpStream::connect(("127.0.0.1", comp_port)).unwrap();
        s3.write_all(&[3]).unwrap();
        let mut len_buf = [0u8; 4];
        s3.read_exact(&mut len_buf).unwrap();
        let len = u32::from_be_bytes(len_buf) as usize;
        let mut body = vec![0u8; len];
        s3.read_exact(&mut body).unwrap();
        let inv: DisplayInventoryResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(inv.version, 1);
        assert_eq!(inv.host_fingerprint, host_fp);
        assert!(!inv.displays.is_empty());
    }

    // 11. Virtual devices probe command
    let vdev_rep = send_ok(&pipe, WireRequest::simple("virtualDevices"));
    assert!(vdev_rep.virtual_devices.is_some());

    // 12. SSH keys CRUD over Named Pipe
    let keys0 = send_ok(&pipe, WireRequest::simple("sshKeys"))
        .ssh_keys
        .unwrap();
    assert!(keys0.is_empty());

    let sample_key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIE2ETestKeyMaterial12345678901== e2e@host";
    let mut add_key = WireRequest::simple("addSshKey");
    add_key.ssh_key = Some(sample_key.into());
    let keys1 = send_ok(&pipe, add_key).ssh_keys.unwrap();
    assert_eq!(keys1.len(), 1);
    assert_eq!(keys1[0].comment, "e2e@host");

    let mut rem_key = WireRequest::simple("removeSshKey");
    rem_key.ssh_key = Some(sample_key.into());
    let keys2 = send_ok(&pipe, rem_key).ssh_keys.unwrap();
    assert!(keys2.is_empty());

    // 13. File transfer config + inbox update + token rotation (raw token redacted over IPC)
    let ft1 = send_ok(&pipe, WireRequest::simple("fileTransferConfig"))
        .file_transfer
        .unwrap();
    assert!(ft1.token_configured);

    let custom_inbox = data_dir.join("custom-inbox");
    let mut set_inbox = WireRequest::simple("setFileInbox");
    set_inbox.file_inbox = Some(custom_inbox.to_string_lossy().to_string());
    let ft2_rep = send_ok(&pipe, set_inbox);
    assert!(custom_inbox.is_dir());
    assert_eq!(
        ft2_rep.state.as_ref().unwrap().file_inbox,
        custom_inbox.to_string_lossy()
    );

    let ft3 = send_ok(&pipe, WireRequest::simple("rotateFileToken"))
        .file_transfer
        .unwrap();
    assert!(ft3.token_configured);

    // 14. Diagnostics over Named Pipe
    let diag = send_ok(&pipe, WireRequest::simple("diagnostics"))
        .diagnostics
        .unwrap();
    assert!(!diag.device_name.is_empty());
    assert!(!diag.architecture.is_empty());

    // 15. Persistence check across process restart
    let mut persist_port = WireRequest::simple("setHostPort");
    persist_port.host_port = Some(49200);
    send_ok(&pipe, persist_port);
    send_ok(&pipe, WireRequest::simple("enableInvite"));

    host.shutdown_via_exit_flag();

    // Relaunch with same data_dir and verify state persisted!
    let pipe2 = format!("ATIPiuLabs.PiuLink.Host.E2E.Restart.{}", std::process::id());
    let comp_port2 = pick_free_port();
    let host2 = HostGuard::spawn(&pipe2, &data_dir, comp_port2, true);
    let st2 = send_ok(&pipe2, WireRequest::simple("language"))
        .state
        .unwrap();
    assert_eq!(st2.host_port, 49200);
    assert!(st2.enabled);
    assert_eq!(st2.languages.unwrap().selected, "en-US");
    assert_eq!(st2.host_fingerprint.as_deref(), Some(host_fp.as_str()));

    host2.shutdown_via_exit_flag();
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn e2e_cli_subcommands_and_msi_flags_against_live_host() {
    let data_dir = temp_data_dir("cli");
    let pipe = format!("ATIPiuLabs.PiuLink.Host.E2E.CLI.{}", std::process::id());
    let comp_port = pick_free_port();

    let host = HostGuard::spawn(&pipe, &data_dir, comp_port, true);

    let run_cli = |args: &[&str]| -> String {
        let out = Command::new(host_cli_bin())
            .args(args)
            .output()
            .unwrap_or_else(|e| panic!("failed to run piulink-host {:?}: {e}", args));
        assert!(
            out.status.success(),
            "piulink-host {:?} failed ({}): stdout={} stderr={}",
            args,
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    };

    let data_str = data_dir.to_string_lossy().to_string();

    // 1. --help
    let help = run_cli(&["--help"]);
    assert!(help.contains("piulink-host doctor"));

    // 2. status --json
    let status_json = run_cli(&["status", "--pipe-name", &pipe, "--json"]);
    let status_val: serde_json::Value = serde_json::from_str(&status_json).unwrap();
    assert_eq!(status_val["ready"], true);

    // 3. doctor --json
    let doctor_json = run_cli(&["doctor", "--data-dir", &data_str, "--json"]);
    let doctor_val: serde_json::Value = serde_json::from_str(&doctor_json).unwrap();
    assert!(doctor_val["DeviceName"].as_str().is_some());

    // 4. check --json
    let check_json = run_cli(&[
        "check",
        "--pipe-name",
        &pipe,
        "--data-dir",
        &data_str,
        "--json",
    ]);
    let check_val: serde_json::Value = serde_json::from_str(&check_json).unwrap();
    assert_eq!(check_val["localAccessRunning"], true);

    // 5. port + set-port + reset default
    let port_json = run_cli(&["port", "--data-dir", &data_str, "--json"]);
    let port_val: serde_json::Value = serde_json::from_str(&port_json).unwrap();
    assert_eq!(port_val["http"], DEFAULT_HTTP_PORT);

    run_cli(&["set-port", "49155", "--data-dir", &data_str]);
    let port_json2 = run_cli(&["port", "--data-dir", &data_str, "--json"]);
    let port_val2: serde_json::Value = serde_json::from_str(&port_json2).unwrap();
    assert_eq!(port_val2["http"], 49155);

    run_cli(&["set-port", "default", "--data-dir", &data_str]);
    let port_json3 = run_cli(&["port", "--data-dir", &data_str, "--json"]);
    let port_val3: serde_json::Value = serde_json::from_str(&port_json3).unwrap();
    assert_eq!(port_val3["http"], DEFAULT_HTTP_PORT);

    // 6. end-stream
    let end_out = run_cli(&["end-stream", "--pipe-name", &pipe]);
    assert!(end_out.contains("closed"));

    // 7. repair-desktop
    let rep_out = run_cli(&["repair-desktop", "--pipe-name", &pipe]);
    assert!(
        rep_out.contains("recovery") || rep_out.contains("恢复") || rep_out.contains("修复"),
        "unexpected repair-desktop output: {rep_out}"
    );

    // 8. probe against live companion port
    let target = format!("127.0.0.1:{comp_port}");
    let probe_json = run_cli(&["probe", &target, "--json"]);
    let probe_val: serde_json::Value = serde_json::from_str(&probe_json).unwrap();
    assert_eq!(probe_val["tcpReachable"], true);

    // 9. One-shot piulink-host-app.exe flags: --status, --repair-desktop, all 6 MSI flags, 2 audio flags, --send
    let status_app = Command::new(host_app_bin())
        .args(["--status", "--pipe-name", &pipe])
        .output()
        .unwrap();
    assert!(status_app.status.success());

    for flag in [
        "--repair-desktop",
        "--msi-install-display",
        "--msi-rollback-display",
        "--msi-commit-display",
        "--msi-install-microphone",
        "--msi-rollback-microphone",
        "--msi-commit-microphone",
        "--save-setup-audio",
        "--restore-setup-audio",
    ] {
        let out = Command::new(host_app_bin())
            .args([flag, "--data-dir", &data_str])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "piulink-host-app {flag} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let sample_file = data_dir.join("send-me.txt");
    std::fs::write(&sample_file, b"hello-send").unwrap();
    let send_out = Command::new(host_app_bin())
        .args([
            "--send",
            sample_file.to_str().unwrap(),
            "--data-dir",
            &data_str,
        ])
        .output()
        .unwrap();
    assert!(send_out.status.success());
    assert!(data_dir.join("staging").join("send-me.txt").is_file());

    host.shutdown_via_exit_flag();
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn e2e_non_silent_tray_mode_launches_and_exits_cleanly() {
    let data_dir = temp_data_dir("tray-live");
    let pipe = format!("ATIPiuLabs.PiuLink.Host.E2E.Tray.{}", std::process::id());
    let comp_port = pick_free_port();

    // Launch WITHOUT --silent to verify Win32 Shell_NotifyIconW + Status Window + LocalAccess coexistence
    let host = HostGuard::spawn(&pipe, &data_dir, comp_port, false);

    let st = send_ok(&pipe, WireRequest::simple("status")).state.unwrap();
    assert!(st.ready);
    assert!(st.companion_listening);

    let mut refresh = WireRequest::simple("hostAction");
    refresh.action_name = Some("refreshStatus".into());
    send_ok(&pipe, refresh);

    let mut repair = WireRequest::simple("hostAction");
    repair.action_name = Some("repairDesktop".into());
    send_ok(&pipe, repair);

    host.shutdown_via_exit_flag();
    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn invite_rotate_matches_windows_client_invite_parse_contract_and_live_displays() {
    let data_dir = temp_data_dir("invite-compat");
    let mut authority = DeviceAccessAuthority::open(data_dir.join("device-access.json")).unwrap();
    let link = authority.rotate_invite().unwrap();

    // Mirror exact `Invite::parse` rules from `apps/windows-client/rust-client/src/devices/network.rs`.
    let (service, fragment) = link
        .trim()
        .split_once("/piulink/join#")
        .expect("invite must contain /piulink/join#");
    let (scheme, host_authority) = service.split_once("://").expect("invite must have scheme");
    assert!(scheme.eq_ignore_ascii_case("https"));
    assert_eq!(host_authority, "47.93.41.226:8443");
    assert!(host_authority.is_ascii());
    assert!(!host_authority.contains(['/', '?', '#', '\\', '@', '%']));

    let parts: Vec<&str> = fragment.splitn(5, '.').collect();
    assert_eq!(
        parts.len(),
        5,
        "invite fragment must have 5 dot-separated parts: {fragment}"
    );
    let [room, id, key, secret, hints] = [parts[0], parts[1], parts[2], parts[3], parts[4]];
    let is_lower_hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    let is_upper_hex = |b: u8| b.is_ascii_digit() || (b'A'..=b'F').contains(&b);

    assert_eq!(room.len(), 64);
    assert!(room.bytes().all(is_lower_hex), "room must be 64 lower-hex");
    assert_eq!(id.len(), 36);
    assert_eq!(Uuid::parse_str(id).unwrap(), authority.host_id());
    assert_eq!(key.len(), 64);
    assert!(key.bytes().all(is_upper_hex), "host_key must be 64 upper-hex");
    assert_eq!(key, authority.host_fingerprint());
    assert_eq!(secret.len(), 64);
    assert!(
        secret.bytes().all(is_upper_hex),
        "access_secret must be 64 upper-hex"
    );
    assert!(hints.is_ascii(), "invite hints must be ASCII: {hints}");

    // Verify real Win32 display enumeration on this host returns >= 1 real display with non-zero resolution.
    let displays = enumerate_displays();
    assert!(!displays.is_empty(), "expected >= 1 real Win32 display");
    for d in &displays {
        assert!(d.width > 0 && d.height > 0, "invalid display size: {d:?}");
        assert!(d.refresh_rate > 0, "invalid refresh rate: {d:?}");
        assert!(!d.windows_name.is_empty());
        assert!(!d.device_id.is_empty());
    }
    eprintln!("LIVE_WIN32_DISPLAYS={}", serde_json::to_string(&displays).unwrap());

    let _ = std::fs::remove_dir_all(&data_dir);
}
