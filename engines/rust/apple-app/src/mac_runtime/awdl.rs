use super::host_ipc::append_disk_log;
use super::paths::host_profile_dir;
use super::MacRuntime;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

impl MacRuntime {
    pub fn set_awdl_suppress(&self, enabled: bool) -> Result<bool, String> {
        let flag = awdl_flag_path();
        if enabled {
            if !awdl_sudoers_ready() {
                authorize_awdl_sudoers()?;
            }
            if let Some(parent) = flag.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&flag, b"1");
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.awdl_suppress_enabled = true;
            if g.active_session_peer.is_some() && !g.awdl_paused {
                g.awdl_paused = true;
                start_awdl_keep_down(&g.awdl_keep_down);
            }
            Ok(true)
        } else {
            let _ = fs::remove_file(&flag);
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.awdl_suppress_enabled = false;
            g.awdl_paused = false;
            g.awdl_keep_down.store(false, Ordering::Release);
            spawn_awdl_toggle(true);
            Ok(false)
        }
    }
}

pub(super) fn awdl_flag_path() -> PathBuf {
    host_profile_dir().join("awdl_suppress.flag")
}

fn awdl_sudoers_ready() -> bool {
    if !Path::new("/etc/sudoers.d/piulink-awdl").exists() {
        return false;
    }
    Command::new("/usr/bin/sudo")
        .args(["-n", "-l", "/sbin/ifconfig", "awdl0", "down"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn authorize_awdl_sudoers() -> Result<(), String> {
    let user_out = Command::new("/usr/bin/whoami")
        .output()
        .map_err(|e| format!("无法获取当前用户名：{e}"))?;
    let user = String::from_utf8_lossy(&user_out.stdout).trim().to_owned();
    if user.is_empty()
        || !user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err("当前用户名包含不支持的字符，无法自动配置 AWDL 权限。".into());
    }
    let script = format!(
        "do shell script \"printf '{user} ALL=(root) NOPASSWD: /sbin/ifconfig awdl0 down, /sbin/ifconfig awdl0 up\\\\n' > /etc/sudoers.d/piulink-awdl && chmod 440 /etc/sudoers.d/piulink-awdl && (visudo -cf /etc/sudoers.d/piulink-awdl || (rm -f /etc/sudoers.d/piulink-awdl && exit 1))\" with administrator privileges"
    );
    let out = Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .output()
        .map_err(|e| format!("拉起管理员授权弹窗失败：{e}"))?;
    if !out.status.success() {
        return Err("未完成管理员授权，无法开启 Wi-Fi 低抖动模式。".into());
    }
    Ok(())
}

pub(super) fn start_awdl_keep_down(flag: &Arc<AtomicBool>) {
    if flag.swap(true, Ordering::AcqRel) {
        return;
    }
    let keep = Arc::clone(flag);
    thread::spawn(move || {
        // macOS airportd/sharingd automatically brings awdl0 back UP within ~1s after
        // a single `ifconfig awdl0 down`; keep enforcing it while streaming is active.
        let mut first = true;
        while keep.load(Ordering::Acquire) {
            let status = Command::new("/usr/bin/sudo")
                .args(["-n", "/sbin/ifconfig", "awdl0", "down"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if first {
                first = false;
                append_disk_log("host.log", &format!("[awdl] keep-down active -> {status:?}"));
                if !status.is_ok_and(|s| s.success()) {
                    keep.store(false, Ordering::Release);
                    break;
                }
            }
            for _ in 0..8 {
                if !keep.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
    });
}

pub(super) fn spawn_awdl_toggle(up: bool) {
    let action = if up { "up" } else { "down" };
    thread::spawn(move || {
        let status = Command::new("/usr/bin/sudo")
            .args(["-n", "/sbin/ifconfig", "awdl0", action])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        append_disk_log(
            "host.log",
            &format!("[awdl] ifconfig awdl0 {action} -> {status:?}"),
        );
    });
}
