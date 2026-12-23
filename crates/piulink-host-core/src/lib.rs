//! Pure-Rust Windows Host Core services (display topology, companion server,
//! file transfer, direct invite, diagnostics, service control, and virtual devices).

pub mod access_authority;
pub mod clipboard;
pub mod companion;
pub mod config;
pub mod diagnostics;
pub mod direct_invite;
pub mod display_topology;
pub mod file_transfer;
pub mod input_focus;
pub mod install;
pub mod invite_bridge;
pub mod local_access;
pub mod microphone;
pub mod models;
pub mod official_links;
pub mod recovery;
pub mod service_control;
pub mod shared_text;
pub mod ssh;
pub mod stream_admin;
pub mod tailscale;
pub mod tls_identity;
pub mod updater;
pub mod virtual_devices;
pub mod wake_on_lan;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime};
    use uuid::Uuid;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "piulink-host-core-{tag}-{}",
            Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn wake_on_lan_parsing_and_mac_formatting() {
        let parsed = wake_on_lan::parse_wake_armed_devices(
            "Intel(R) Ethernet Controller\r\nNONE\r\nintel(r) ethernet controller\nRealtek PCIe GbE\n",
        );
        assert_eq!(
            parsed,
            vec!["Intel(R) Ethernet Controller", "Realtek PCIe GbE"]
        );
        assert_eq!(wake_on_lan::format_mac_address(&[]), "Unavailable");
        assert_eq!(
            wake_on_lan::format_mac_address(&[0xaa, 0xbb, 0xcc, 0x01, 0x02, 0x03]),
            "AA-BB-CC-01-02-03"
        );
    }

    #[test]
    fn tailscale_json_and_legacy_preferences_parsing() {
        let json = r#"
        // leading comment
        {
            "RouteAll": true,
            "CorpDNS": "true",
            "ShieldsUp": false,
            "RunSSH": true,
            "AutoUpdate": { "Apply": true },
            "WantRunning": true,
        }
        "#;
        let prefs = tailscale::parse_preferences(json).unwrap();
        assert!(prefs.accept_routes);
        assert!(prefs.accept_dns);
        assert!(!prefs.shields_up);
        assert!(prefs.run_ssh);
        assert!(prefs.auto_update);
        assert!(prefs.want_running);

        let legacy = "RouteAll: true\nAutoUpdate: {Check:true Apply: true}\nWantRunning=true\n";
        let legacy_prefs = tailscale::parse_preferences(legacy).unwrap();
        assert!(legacy_prefs.accept_routes);
        assert!(legacy_prefs.auto_update);
        assert!(legacy_prefs.want_running);

        assert!(tailscale::parse_preferences("not valid prefs").is_none());
    }

    #[test]
    fn install_sha256_and_authenticode_missing_file() {
        let dir = temp_dir("install");
        let file = dir.join("sample.bin");
        std::fs::write(&file, b"hello piulink").unwrap();
        let digest = install::sha256_file(&file).unwrap();
        assert_eq!(digest.len(), 64);
        assert!(install::verify_sha256_file(&file, &digest.to_uppercase()).unwrap());

        let auth = install::verify_authenticode(
            dir.join("missing.exe").to_str().unwrap(),
            "CN=Test",
            "ABCD",
        );
        assert!(!auth.is_valid);
        assert_eq!(auth.message, "The signed file does not exist.");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_text_create_delete_and_prune() {
        let dir = temp_dir("shared-text");
        let id = shared_text::create_shared_text_in(&dir, "shared payload").unwrap();
        let path = shared_text::path_for_in(&dir, id);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "shared payload");
        assert!(shared_text::is_valid_shared_text_stem(&id.simple().to_string()));
        assert!(shared_text::is_valid_shared_text_stem(&format!(
            "20261212-153000-{}",
            id.simple()
        )));
        assert!(!shared_text::is_valid_shared_text_stem("not-a-guid"));

        // Future clock (> 7 days) prunes the file.
        let future = SystemTime::now() + Duration::from_secs(8 * 24 * 60 * 60);
        assert_eq!(shared_text::prune_expired_in(&dir, future), 1);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_config_port_and_recovery_journal_roundtrip() {
        let dir = temp_dir("config");
        let cfg = config::HostConfig::new(dir.clone());
        assert_eq!(cfg.get_configured_http_port(), config::DEFAULT_HTTP_PORT);
        cfg.set_configured_http_port(Some(49100)).unwrap();
        assert_eq!(cfg.get_configured_http_port(), 49100);
        assert_eq!(cfg.derived_ports().https, 49095);
        assert_eq!(cfg.derived_ports().rtsp, 49121);
        assert!(cfg.set_configured_http_port(Some(80)).is_err());

        let journal = recovery::DisplayRecoveryJournal::new(dir.join("recovery.json"));
        let entry = journal
            .begin_session(vec!["DISPLAY1".into()], true, vec![])
            .unwrap();
        assert_eq!(journal.load_pending().unwrap().session_id, entry.session_id);
        // This is a serialization test. Never restore the user's live displays.
        let report = journal.repair_desktop_with(|entry| {
            assert_eq!(entry.physical_displays, ["DISPLAY1"]);
            display_topology::JournalRestoreOutcome {
                restored_windows: 0,
                physical_restored: true,
                virtual_display_cleared: true,
                succeeded: true,
            }
        }).unwrap();
        assert!(report.had_pending_journal);
        assert!(report.virtual_display_cleared);
        assert!(journal.load_pending().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn device_access_authority_password_invite_and_devices() {
        let dir = temp_dir("authority");
        let mut auth =
            access_authority::DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
        assert_eq!(auth.host_fingerprint().len(), 64);
        assert!(!auth.has_password());
        auth.set_password(None, "PiuLinkPass123").unwrap();
        assert!(auth.has_password());
        assert!(auth.verify_password("PiuLinkPass123"));
        assert!(!auth.verify_password("wrong"));

        let link = auth.enable_invite().unwrap();
        assert!(link.starts_with(&format!("{}join#", access_authority::INVITE_SERVICE_BASE)));
        assert!(auth.invite_enabled());

        let fp = "AB".repeat(32);
        auth.register_device(&fp, "My Tablet", false).unwrap();
        assert_eq!(auth.devices().len(), 1);
        assert_eq!(
            auth.trust_device(&fp, true).unwrap(),
            access_authority::DeviceOutcome::Changed
        );
        assert!(auth.devices()[0].trusted);
        assert_eq!(
            auth.remove_device(&fp).unwrap(),
            access_authority::DeviceOutcome::Changed
        );
        assert!(auth.devices().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn display_companion_tcp_server_serves_fingerprint_and_inventory() {
        let fp = "CD".repeat(32);
        let mut server =
            companion::DisplayCompanionServer::start("127.0.0.1:0".parse().unwrap(), fp.clone())
                .unwrap();
        let addr = server.local_addr();

        // Marker 2: 64-byte host fingerprint
        let mut s1 = TcpStream::connect(addr).unwrap();
        s1.write_all(&[2]).unwrap();
        let mut got = [0u8; 64];
        s1.read_exact(&mut got).unwrap();
        assert_eq!(std::str::from_utf8(&got).unwrap(), fp);

        // Marker 3: Display inventory JSON
        let mut s2 = TcpStream::connect(addr).unwrap();
        s2.write_all(&[3]).unwrap();
        let mut len_buf = [0u8; 4];
        s2.read_exact(&mut len_buf).unwrap();
        let len = u32::from_be_bytes(len_buf) as usize;
        let mut body = vec![0u8; len];
        s2.read_exact(&mut body).unwrap();
        let inv: companion::DisplayInventoryResponse = serde_json::from_slice(&body).unwrap();
        assert_eq!(inv.version, 1);
        assert_eq!(inv.host_fingerprint, fp);
        assert!(!inv.displays.is_empty());

        server.stop();
    }

    #[cfg(windows)]
    #[test]
    fn windows_named_pipe_local_access_roundtrip() {
        let dir = temp_dir("pipe");
        let pipe_name = format!("ATIPiuLabs.PiuLink.Host.UnitTest.{}", Uuid::new_v4().simple());
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(local_access::HostRuntimeState::new(
            config::HostConfig::new(dir.clone()),
            access_authority::DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap(),
            recovery::DisplayRecoveryJournal::new(dir.join("recovery.json")),
            stop.clone(),
        )));

        let server = local_access::LocalAccessServer::new(&pipe_name, state.clone());
        let handle = std::thread::spawn(move || server.serve_blocking().unwrap());

        // 1. status
        let reply = local_access::LocalAccessClient::send(
            &pipe_name,
            &local_access::WireRequest::simple("status"),
            5000,
        )
        .unwrap();
        assert_eq!(reply.version, 1);
        let st = reply.state.unwrap();
        assert!(st.ready);
        assert!(!st.enabled);
        assert_eq!(st.host_port, config::DEFAULT_HTTP_PORT);

        // 2. Without password: local settings succeed, while enabling invite/public/trusted-device requires a host password
        let mut pref_req = local_access::WireRequest::simple("setHostPref");
        pref_req.pref_name = Some("autoStart".into());
        pref_req.pref_value = Some(false);
        assert!(local_access::LocalAccessClient::send(&pipe_name, &pref_req, 5000)
            .unwrap()
            .error
            .is_none());

        let rep_no_pwd = local_access::LocalAccessClient::send(
            &pipe_name,
            &local_access::WireRequest::simple("enableInvite"),
            5000,
        )
        .unwrap();
        assert_eq!(
            rep_no_pwd.error.as_deref(),
            Some("Host password is required for this operation.")
        );

        // 3. setLanguage canonicalizes case
        let mut lang_req = local_access::WireRequest::simple("setLanguage");
        lang_req.language_code = Some("en-us".to_string());
        let reply = local_access::LocalAccessClient::send(&pipe_name, &lang_req, 5000).unwrap();
        assert_eq!(reply.state.unwrap().languages.unwrap().selected, "en-US");

        // 3b. createApproval rejects > 140 UTF-16 or control chars
        let mut bad_app = local_access::WireRequest::simple("createApproval");
        bad_app.approval_label = Some("A".repeat(141));
        assert!(local_access::LocalAccessClient::send(&pipe_name, &bad_app, 5000)
            .unwrap()
            .error
            .is_some());
        let mut ctrl_app = local_access::WireRequest::simple("createApproval");
        ctrl_app.approval_label = Some("Device\nEvil".to_string());
        assert!(local_access::LocalAccessClient::send(&pipe_name, &ctrl_app, 5000)
            .unwrap()
            .error
            .is_some());

        // 3c. fileTransferConfig redacts raw token
        let ft_reply = local_access::LocalAccessClient::send(
            &pipe_name,
            &local_access::WireRequest::simple("fileTransferConfig"),
            5000,
        )
        .unwrap();
        assert!(ft_reply.file_transfer.as_ref().unwrap().token_configured);
        let ft_json = serde_json::to_string(&ft_reply).unwrap();
        assert!(!ft_json.contains("\"token\""));

        // 3d. A stalled client holding the pipe open without writing MUST NOT block other clients
        let stalled_path = local_access::full_pipe_path(&pipe_name);
        let _stalled = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&stalled_path)
            .unwrap();
        let fast_reply = local_access::LocalAccessClient::send(
            &pipe_name,
            &local_access::WireRequest::simple("status"),
            2000,
        )
        .unwrap();
        assert!(fast_reply.state.unwrap().ready);
        drop(_stalled);

        // 3e. Password gating on privileged commands & revealPassword
        let mut set_pwd = local_access::WireRequest::simple("setPassword");
        set_pwd.new_password = Some("HostGuardPass99".to_string());
        let pwd_rep = local_access::LocalAccessClient::send(&pipe_name, &set_pwd, 5000).unwrap();
        assert!(pwd_rep.state.unwrap().has_password);

        // Once a host password is set, enableInvite & local setHostPref/hostAction work seamlessly
        let inv_rep = local_access::LocalAccessClient::send(
            &pipe_name,
            &local_access::WireRequest::simple("enableInvite"),
            5000,
        )
        .unwrap();
        let st = inv_rep.state.unwrap();
        assert!(st.enabled);
        assert!(st
            .link
            .as_deref()
            .unwrap()
            .starts_with(&format!("{}join#", access_authority::INVITE_SERVICE_BASE)));

        let mut pref_ok = local_access::WireRequest::simple("setHostPref");
        pref_ok.pref_name = Some("autoStart".into());
        pref_ok.pref_value = Some(false);
        assert!(local_access::LocalAccessClient::send(&pipe_name, &pref_ok, 5000)
            .unwrap()
            .error
            .is_none());

        // Local same-user commands reject an explicitly supplied wrong password
        for cmd in [
            "addSshKey",
            "removeSshKey",
            "setFileInbox",
            "rotateFileToken",
            "approve",
            "revealPassword",
            "exit",
        ] {
            let mut req = local_access::WireRequest::simple(cmd);
            req.password = Some("WrongPassword99".into());
            let rep = local_access::LocalAccessClient::send(&pipe_name, &req, 5000).unwrap();
            assert!(
                rep.error.is_some(),
                "command '{cmd}' must reject an explicitly supplied wrong password"
            );
        }

        // Local same-user revealPassword succeeds without re-entering the password
        let reveal_rep = local_access::LocalAccessClient::send(
            &pipe_name,
            &local_access::WireRequest::simple("revealPassword"),
            5000,
        )
        .unwrap();
        assert!(
            reveal_rep.error.is_none(),
            "local revealPassword must succeed without re-entering password: {:?}",
            reveal_rep.error
        );

        // registerDevice with trusted=true and wrong password must fail
        let mut reg_trusted = local_access::WireRequest::simple("registerDevice");
        reg_trusted.device_fingerprint = Some("AB".repeat(32));
        reg_trusted.name = Some("Sneaky".into());
        reg_trusted.device_trusted = Some(true);
        reg_trusted.password = Some("WrongPassword99".into());
        assert!(
            local_access::LocalAccessClient::send(&pipe_name, &reg_trusted, 5000)
                .unwrap()
                .error
                .is_some()
        );

        // Local hostAction without password succeeds (or returns an honest elevation error
        // for driver actions when allow_shell_launch=false), never a password error.
        for action in ["createVdd", "repairDesktop", "endStream"] {
            let mut req = local_access::WireRequest::simple("hostAction");
            req.action_name = Some(action.into());
            let rep = local_access::LocalAccessClient::send(&pipe_name, &req, 5000).unwrap();
            assert!(
                rep.error.is_none(),
                "local hostAction '{action}' must not fail without password: {:?}",
                rep.error
            );
        }
        {
            let mut req = local_access::WireRequest::simple("hostAction");
            req.action_name = Some("disableVdd".into());
            let rep = local_access::LocalAccessClient::send(&pipe_name, &req, 5000).unwrap();
            assert!(
                rep.error
                    .as_deref()
                    .is_some_and(|e| e.contains("elevated driver control")),
                "local hostAction 'disableVdd' must return honest elevation error when allow_shell_launch=false: {:?}",
                rep.error
            );
        }

        // 4. exit with valid password shuts down server cleanly
        let mut exit_req = local_access::WireRequest::simple("exit");
        exit_req.password = Some("HostGuardPass99".to_string());
        let reply = local_access::LocalAccessClient::send(&pipe_name, &exit_req, 5000).unwrap();
        assert!(reply.state.is_some());
        assert!(stop.load(Ordering::SeqCst));

        handle.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
