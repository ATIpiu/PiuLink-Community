use super::host_ipc::append_disk_log;
use super::paths::host_profile_dir;
use super::MacRuntime;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

const SUDOERS_PATH: &str = "/etc/sudoers.d/piulink-awdl";

fn awdl_active_marker_path() -> PathBuf {
    host_profile_dir().join("awdl_paused.lock")
}

fn log_awdl_dedup(line: &str) {
    static LAST_LOG: OnceLock<Mutex<String>> = OnceLock::new();
    let lock = LAST_LOG.get_or_init(|| Mutex::new(String::new()));
    let mut prev = lock.lock().unwrap_or_else(|e| e.into_inner());
    if prev.as_str() != line {
        *prev = line.to_owned();
        drop(prev);
        append_disk_log("host.log", line);
    }
}

/// Checks `awdl0` UP flag via `getifaddrs` without spawning a subprocess.
fn is_awdl0_up() -> Option<bool> {
    let mut addrs: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut addrs) } != 0 {
        return None;
    }
    let mut cur = addrs;
    let mut found_up = None;
    while !cur.is_null() {
        let ifa = unsafe { &*cur };
        if !ifa.ifa_name.is_null() {
            let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) };
            if name.to_bytes() == b"awdl0" {
                found_up = Some((ifa.ifa_flags as i32 & libc::IFF_UP) != 0);
                break;
            }
        }
        cur = ifa.ifa_next;
    }
    unsafe { libc::freeifaddrs(addrs) };
    found_up
}

pub(super) fn recover_awdl_if_stale() {
    let marker = awdl_active_marker_path();
    if marker.exists() {
        let _ = fs::remove_file(&marker);
        if is_awdl0_up() == Some(false) && awdl_sudoers_ready() {
            spawn_awdl_toggle(true);
        }
    }
}

pub(super) fn restore_awdl_sync_if_paused(shared: &Arc<Mutex<super::host_ipc::HostShared>>) {
    let was_paused = {
        let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
        g.awdl_keep_down.store(false, Ordering::Release);
        let p = g.awdl_paused;
        g.awdl_paused = false;
        p
    };
    if was_paused || awdl_active_marker_path().exists() {
        let _ = fs::remove_file(awdl_active_marker_path());
        if awdl_sudoers_ready() {
            let _ = Command::new("/usr/bin/sudo")
                .args(["-n", "/sbin/ifconfig", "awdl0", "up"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

impl MacRuntime {
    pub fn set_awdl_suppress(&self, enabled: bool) -> Result<bool, String> {
        let flag = awdl_flag_path();
        if enabled {
            if !awdl_sudoers_ready() {
                authorize_awdl_sudoers()?;
            }
            if let Some(parent) = flag.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("创建 AWDL 配置目录失败：{e}"))?;
            }
            fs::write(&flag, b"1").map_err(|e| format!("保存 AWDL 开关状态失败：{e}"))?;
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.awdl_suppress_enabled = true;
            if g.active_session_peer.is_some() && !g.awdl_paused {
                g.awdl_paused = true;
                start_awdl_keep_down(&g.awdl_keep_down);
            }
            Ok(true)
        } else {
            if let Err(e) = fs::remove_file(&flag) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    return Err(format!("移除 AWDL 开关状态失败：{e}"));
                }
            }
            let _ = fs::remove_file(awdl_active_marker_path());
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.awdl_suppress_enabled = false;
            g.awdl_paused = false;
            g.awdl_keep_down.store(false, Ordering::Release);
            drop(g);
            cleanup_awdl_sudoers_and_restore();
            Ok(false)
        }
    }
}

pub(super) fn awdl_flag_path() -> PathBuf {
    host_profile_dir().join("awdl_suppress.flag")
}

fn awdl_sudoers_ready() -> bool {
    let path = Path::new(SUDOERS_PATH);
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != 0 || meta.gid() != 0 || (meta.mode() & 0o777) != 0o440 {
            return false;
        }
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
        "do shell script \"printf '{user} ALL=(root) NOPASSWD: /sbin/ifconfig awdl0 down, /sbin/ifconfig awdl0 up, /bin/rm -f /etc/sudoers.d/piulink-awdl\\\\n' > /etc/sudoers.d/piulink-awdl && chown root:wheel /etc/sudoers.d/piulink-awdl && chmod 440 /etc/sudoers.d/piulink-awdl && (visudo -cf /etc/sudoers.d/piulink-awdl || (rm -f /etc/sudoers.d/piulink-awdl && exit 1))\" with administrator privileges"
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

fn cleanup_awdl_sudoers_and_restore() {
    thread::spawn(move || {
        let status = Command::new("/usr/bin/sudo")
            .args(["-n", "/sbin/ifconfig", "awdl0", "up"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        log_awdl_dedup(&format!("[awdl] ifconfig awdl0 up -> {status:?}"));
        if Path::new(SUDOERS_PATH).exists() {
            let rm_status = Command::new("/usr/bin/sudo")
                .args(["-n", "/bin/rm", "-f", SUDOERS_PATH])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            log_awdl_dedup(&format!("[awdl] cleanup sudoers -> {rm_status:?}"));
        }
    });
}

pub(super) fn start_awdl_keep_down(flag: &Arc<AtomicBool>) {
    if flag.swap(true, Ordering::AcqRel) {
        return;
    }
    let keep = Arc::clone(flag);
    thread::spawn(move || {
        let marker = awdl_active_marker_path();
        if let Some(parent) = marker.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&marker, b"1");
        let mut first = true;
        let mut idle_checks = 0u32;
        while keep.load(Ordering::Acquire) {
            let needs_down = first || is_awdl0_up().unwrap_or(true);
            if needs_down {
                idle_checks = 0;
                let status = Command::new("/usr/bin/sudo")
                    .args(["-n", "/sbin/ifconfig", "awdl0", "down"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                if first {
                    first = false;
                    log_awdl_dedup(&format!("[awdl] keep-down active -> {status:?}"));
                }
                if !status.is_ok_and(|s| s.success()) {
                    keep.store(false, Ordering::Release);
                    break;
                }
            } else {
                idle_checks = idle_checks.saturating_add(1);
            }
            // Adaptive check cadence (1.2s .. 3.0s) via 100ms sleep chunks for fast stop response.
            let steps = (12 + (idle_checks.min(6) * 3)) as usize;
            for _ in 0..steps {
                if !keep.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    });
}

pub(super) fn spawn_awdl_toggle(up: bool) {
    let action = if up { "up" } else { "down" };
    if up {
        let _ = fs::remove_file(awdl_active_marker_path());
    }
    thread::spawn(move || {
        let status = Command::new("/usr/bin/sudo")
            .args(["-n", "/sbin/ifconfig", "awdl0", action])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        log_awdl_dedup(&format!("[awdl] ifconfig awdl0 {action} -> {status:?}"));
    });
}
