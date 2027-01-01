use std::fs;
use std::io::{Read, Write};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct HelperPaths {
    pub host_dir: PathBuf,
    pub host_bin: PathBuf,
    pub capture_bin: PathBuf,
    pub virtual_display_bin: PathBuf,
    pub microphone_bin: PathBuf,
    pub mic_capture_bin: PathBuf,
    pub stream_bin: PathBuf,
    pub directory_transfer_bin: PathBuf,
    pub signer_bin: PathBuf,
    pub direct_bin: Option<PathBuf>,
}

impl HelperPaths {
    pub fn locate() -> Self {
        let exe_helpers = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .and_then(|d| {
                let up = d.join("../Helpers");
                if up.join("PiuLinkHost.app/Contents/MacOS/PiuLinkHost").exists() {
                    Some(up)
                } else {
                    let sub = d.join("Helpers");
                    if sub.join("PiuLinkHost.app/Contents/MacOS/PiuLinkHost").exists() {
                        Some(sub)
                    } else {
                        None
                    }
                }
            });

        let fallback_helpers = PathBuf::from("/Applications/PiuLink.app/Contents/Helpers");
        let helpers_root = exe_helpers.unwrap_or(fallback_helpers);

        let host_dir = {
            let local = helpers_root.join("PiuLinkHost.app/Contents/MacOS");
            if local.join("PiuLinkHost").exists() {
                local
            } else {
                PathBuf::from("/Applications/PiuLink.app/Contents/Helpers/PiuLinkHost.app/Contents/MacOS")
            }
        };

        let stream_bin = {
            let local = helpers_root.join("PiuLinkStream.app/Contents/MacOS/PiuLinkStream");
            if local.exists() {
                local
            } else {
                PathBuf::from("/Applications/PiuLink.app/Contents/Helpers/PiuLinkStream.app/Contents/MacOS/PiuLinkStream")
            }
        };

        let direct_bin = [
            helpers_root.join("../MacOS/piulink-direct"),
            helpers_root.join("piulink-direct"),
        ]
        .into_iter()
        .find(|p| p.exists());

        let signer_bin = {
            let local = helpers_root.join("PiuLinkDeviceSigner");
            if local.exists() {
                local
            } else {
                PathBuf::from("/Applications/PiuLink.app/Contents/Helpers/PiuLinkDeviceSigner")
            }
        };

        let mic_capture_bin = {
            let local = helpers_root.join("PiuLinkMicrophoneCapture");
            if local.exists() {
                local
            } else {
                PathBuf::from("/Applications/PiuLink.app/Contents/Helpers/PiuLinkMicrophoneCapture")
            }
        };

        Self {
            host_bin: host_dir.join("PiuLinkHost"),
            capture_bin: host_dir.join("PiuLinkCapture"),
            virtual_display_bin: host_dir.join("PiuLinkVirtualDisplay"),
            microphone_bin: host_dir.join("PiuLinkMicrophone"),
            mic_capture_bin,
            directory_transfer_bin: host_dir.join("PiuLinkDirectoryTransfer"),
            signer_bin,
            direct_bin,
            host_dir,
            stream_bin,
        }
    }
}

pub(super) fn home_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME").filter(|s| !s.is_empty()) {
        return PathBuf::from(home);
    }
    #[cfg(unix)]
    {
        let uid = unsafe { libc::geteuid() };
        let pw = unsafe { libc::getpwuid(uid) };
        if !pw.is_null() {
            let dir_ptr = unsafe { (*pw).pw_dir };
            if !dir_ptr.is_null() {
                let cstr = unsafe { std::ffi::CStr::from_ptr(dir_ptr) };
                if !cstr.to_bytes().is_empty() {
                    use std::os::unix::ffi::OsStrExt;
                    return PathBuf::from(std::ffi::OsStr::from_bytes(cstr.to_bytes()));
                }
            }
        }
        // Never fall back to world-writable `/tmp` directly; create a per-UID `0o700` dir.
        let fallback = std::env::temp_dir().join(format!("piulink-home-{uid}"));
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let _ = fs::DirBuilder::new().recursive(true).mode(0o700).create(&fallback);
        let _ = fs::set_permissions(&fallback, fs::Permissions::from_mode(0o700));
        return fallback;
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join("piulink-home")
    }
}

pub fn app_support_dir() -> PathBuf {
    home_dir().join("Library/Application Support/PiuLink")
}

pub fn host_profile_dir() -> PathBuf {
    app_support_dir().join("Host")
}

pub fn file_inbox_dir() -> PathBuf {
    home_dir().join("Downloads/PiuLink")
}

pub fn hosts_json_path() -> PathBuf {
    app_support_dir().join("hosts.json")
}

pub fn rendezvous_servers_json_path() -> PathBuf {
    host_profile_dir().join("rendezvous_servers.json")
}

pub fn host_onboarding_json_path() -> PathBuf {
    app_support_dir().join("host_onboarding.json")
}

pub fn custom_shortcuts_json_path() -> PathBuf {
    app_support_dir().join("custom_shortcuts.json")
}

pub fn custom_port_json_path() -> PathBuf {
    app_support_dir().join("custom_port.json")
}

pub fn notices_json_path() -> PathBuf {
    app_support_dir().join("notices.json")
}

/// Extracts the enclosing `.app` bundle path from an executable path, if any.
pub(crate) fn enclosing_app_bundle(exe_path: &Path) -> Option<PathBuf> {
    exe_path
        .ancestors()
        .find(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("app")))
        .map(Path::to_path_buf)
}

/// Checks whether the running macOS app is launched from Gatekeeper App Translocation
/// or outside `/Applications` (where TCC CDHash/path bindings easily break across updates).
/// Returns `(has_issue, warning_message, display_bundle_path)`.
pub(crate) fn detect_app_install_issue(exe_path: &Path) -> (bool, Option<String>, String) {
    let full = exe_path.to_string_lossy();
    let bundle = enclosing_app_bundle(exe_path);
    let bundle_str = bundle
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| full.to_string());

    if full.contains("/AppTranslocation/") {
        return (
            true,
            Some(
                "检测到 PiuLink 正在 macOS 临时沙盒路径（App Translocation）中运行，授权录屏或辅助功能将无法生效。请退出后将 PiuLink.app 拖入「应用程序（/Applications）」，并在终端执行 xattr -dr com.apple.quarantine /Applications/PiuLink.app 后重新打开。"
                    .to_owned(),
            ),
            bundle_str,
        );
    }

    if let Some(ref app_dir) = bundle {
        let app_str = app_dir.to_string_lossy();
        let in_system_apps = app_str.starts_with("/Applications/");
        let in_user_apps = home_dir()
            .join("Applications")
            .to_str()
            .is_some_and(|prefix| app_str.starts_with(prefix));
        let in_dev_target = app_str.contains("/target/");
        if !in_system_apps && !in_user_apps && !in_dev_target {
            return (
                true,
                Some(format!(
                    "当前 PiuLink.app 位于 {app_str}，未安装在 /Applications 目录。为避免路径漂移或覆盖升级导致系统权限失效，请先将其移入「应用程序（/Applications）」并清除隔离属性后再授权。"
                )),
                bundle_str,
            );
        }
    }

    (false, None, bundle_str)
}

pub(crate) fn current_app_install_check() -> (bool, Option<String>, String) {
    match std::env::current_exe() {
        Ok(exe) => detect_app_install_issue(&exe),
        Err(_) => (false, None, "/Applications/PiuLink.app".into()),
    }
}

/// Resolves the `.app` bundle path to register in LaunchAgents so `launchd` launches via
/// LaunchServices (`/usr/bin/open -a <bundle>`) and preserves the outer `.app` TCC chain.
pub(crate) fn resolved_app_bundle_path_for_launch_agent() -> String {
    if let Ok(exe) = std::env::current_exe() {
        if !exe.to_string_lossy().contains("/AppTranslocation/") {
            if let Some(bundle) = enclosing_app_bundle(&exe) {
                return bundle.display().to_string();
            }
        }
    }
    "/Applications/PiuLink.app".into()
}

pub(super) fn run_bounded_cmd(bin: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    if !bin.exists() {
        return Err(format!("missing helper: {}", bin.display()));
    }
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {e}", bin.display()))?;

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut out = String::new();
                let mut err = String::new();
                if let Some(mut s) = child.stdout.take() {
                    let _ = s.read_to_string(&mut out);
                }
                if let Some(mut s) = child.stderr.take() {
                    let _ = s.read_to_string(&mut err);
                }
                if status.success() {
                    return Ok(out);
                }
                return Err(format!(
                    "{} exited with {}: {}",
                    bin.display(),
                    status,
                    err.trim()
                ));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{} timed out", bin.display()));
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(format!("wait failed: {e}")),
        }
    }
}

pub fn local_machine_name() -> String {
    if let Ok(out) = Command::new("scutil").args(["--get", "ComputerName"]).output() {
        if out.status.success() {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !name.is_empty() {
                return name;
            }
        }
    }
    if let Ok(out) = Command::new("hostname").arg("-s").output() {
        if out.status.success() {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !name.is_empty() {
                return name;
            }
        }
    }
    "PiuLink Mac".into()
}

pub(crate) fn parse_ifconfig_local_ipv4s(text: &str) -> Vec<Ipv4Addr> {
    struct IfaceV4Block {
        name: String,
        eligible: bool,
        inactive: bool,
        addrs: Vec<Ipv4Addr>,
    }

    let mut blocks: Vec<IfaceV4Block> = Vec::new();
    let mut current: Option<IfaceV4Block> = None;

    for line in text.lines() {
        if !line.starts_with(char::is_whitespace) {
            if let Some((raw_name, rest)) = line.split_once(':') {
                if let Some(prev) = current.take() {
                    if prev.eligible && !prev.inactive && !prev.addrs.is_empty() {
                        blocks.push(prev);
                    }
                }
                let name = raw_name.trim().to_owned();
                let flags_eligible = if let (Some(lt), Some(gt)) = (rest.find('<'), rest.find('>'))
                {
                    if lt < gt {
                        let flags = &rest[lt + 1..gt];
                        let is_up = flags.split(',').any(|f| f.trim() == "UP");
                        let is_loop = flags.split(',').any(|f| f.trim() == "LOOPBACK");
                        is_up && !is_loop
                    } else {
                        !rest.contains("LOOPBACK")
                    }
                } else {
                    !rest.contains("LOOPBACK")
                };
                current = Some(IfaceV4Block {
                    eligible: flags_eligible
                        && !crate::p2p_rendezvous::is_excluded_apple_iface(&name),
                    name,
                    inactive: false,
                    addrs: Vec::new(),
                });
                continue;
            }
        }

        let Some(ref mut block) = current else {
            continue;
        };
        if !block.eligible {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case("status: inactive") {
            block.inactive = true;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("inet ") {
            if let Some(ip_str) = rest.split_whitespace().next() {
                if let Ok(ip) = ip_str.parse::<Ipv4Addr>() {
                    if !ip.is_loopback() && is_local_hint_ipv4(ip) && !block.addrs.contains(&ip) {
                        block.addrs.push(ip);
                    }
                }
            }
        }
    }
    if let Some(prev) = current {
        if prev.eligible && !prev.inactive && !prev.addrs.is_empty() {
            blocks.push(prev);
        }
    }

    let mut en_rfc1918 = Vec::new();
    let mut other_rfc1918 = Vec::new();
    let mut cgnat = Vec::new();
    for block in blocks {
        let is_en = block.name.to_ascii_lowercase().starts_with("en");
        for ip in block.addrs {
            let [a, b, _, _] = ip.octets();
            let is_rfc1918 = a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168);
            if is_rfc1918 {
                if is_en {
                    if !en_rfc1918.contains(&ip) {
                        en_rfc1918.push(ip);
                    }
                } else if !other_rfc1918.contains(&ip) && !en_rfc1918.contains(&ip) {
                    other_rfc1918.push(ip);
                }
            } else if !cgnat.contains(&ip) {
                cgnat.push(ip);
            }
        }
    }
    for ip in other_rfc1918 {
        if !en_rfc1918.contains(&ip) {
            en_rfc1918.push(ip);
        }
    }
    for ip in cgnat {
        if !en_rfc1918.contains(&ip) {
            en_rfc1918.push(ip);
        }
    }
    en_rfc1918
}

pub fn local_rfc1918_ipv4s() -> Vec<Ipv4Addr> {
    let Ok(out) = Command::new("/sbin/ifconfig")
        .output()
        .or_else(|_| Command::new("ifconfig").output())
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_ifconfig_local_ipv4s(&text)
}

fn is_local_hint_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168) || (a == 100 && (64..=127).contains(&b))
}

pub(super) fn random_hex_32() -> String {
    let mut buf = [0u8; 32];
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        if f.read_exact(&mut buf).is_ok() {
            let mut s = String::with_capacity(64);
            for b in buf {
                use std::fmt::Write;
                let _ = write!(s, "{b:02x}");
            }
            return s;
        }
    }
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

pub(super) fn sha256_hex(input: &[u8]) -> Option<String> {
    let mut child = Command::new("/usr/bin/openssl")
        .args(["dgst", "-sha256", "-hex"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let hex = text.rsplit('=').next()?.trim().to_ascii_lowercase();
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ifconfig_local_ipv4s_excludes_virtual_tunnels_and_prioritizes_en() {
        let sample = "\
lo0: flags=8049<UP,LOOPBACK,RUNNING,MULTICAST> mtu 16384
\tinet 127.0.0.1 netmask 0xff000000
utun2: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1380
\tinet 100.88.1.2 --> 100.88.1.2 netmask 0xffffffff
utun3: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1500
\tinet 10.8.0.2 --> 10.8.0.1 netmask 0xffffffff
bridge100: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tinet 192.168.64.1 netmask 0xffffff00 broadcast 192.168.64.255
vmenet0: flags=8963<UP,BROADCAST,SMART,RUNNING,PROMISC,SIMPLEX,MULTICAST> mtu 1500
\tinet 192.168.65.1 netmask 0xffffff00
vmnet8: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tinet 192.168.120.1 netmask 0xffffff00
feth0: flags=8843<UP,BROADCAST,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tinet 192.168.99.1 netmask 0xffffff00
pdp_ip0: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1500
\tinet 10.20.30.40 --> 10.20.30.1 netmask 0xffffffff
en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tinet 192.168.1.42 netmask 0xffffff00 broadcast 192.168.1.255
\tstatus: active
";
        assert_eq!(
            parse_ifconfig_local_ipv4s(sample),
            vec![
                Ipv4Addr::new(192, 168, 1, 42),
                Ipv4Addr::new(10, 20, 30, 40),
            ]
        );
    }

    #[test]
    fn detect_app_install_issue_flags_translocation_and_downloads() {
        let (translocated, warn, bundle) = detect_app_install_issue(Path::new(
            "/private/var/folders/ab/cd/T/AppTranslocation/1234-5678/d/PiuLink.app/Contents/MacOS/piulink-mac",
        ));
        assert!(translocated);
        assert!(warn.as_deref().unwrap_or("").contains("App Translocation"));
        assert!(bundle.ends_with("PiuLink.app"));

        let (downloads_issue, warn2, _) = detect_app_install_issue(Path::new(
            "/Users/alice/Downloads/PiuLink.app/Contents/MacOS/piulink-mac",
        ));
        assert!(downloads_issue);
        assert!(warn2.as_deref().unwrap_or("").contains("/Applications"));

        let (ok_issue, warn3, ok_bundle) = detect_app_install_issue(Path::new(
            "/Applications/PiuLink.app/Contents/MacOS/piulink-mac",
        ));
        assert!(!ok_issue);
        assert!(warn3.is_none());
        assert_eq!(ok_bundle, "/Applications/PiuLink.app");
    }
}
