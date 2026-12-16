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
            helpers_root.join("../Resources/managed/piulink-direct"),
            PathBuf::from("/Applications/PiuLink.app/Contents/Resources/managed/piulink-direct"),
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

        Self {
            host_bin: host_dir.join("PiuLinkHost"),
            capture_bin: host_dir.join("PiuLinkCapture"),
            virtual_display_bin: host_dir.join("PiuLinkVirtualDisplay"),
            microphone_bin: host_dir.join("PiuLinkMicrophone"),
            directory_transfer_bin: host_dir.join("PiuLinkDirectoryTransfer"),
            signer_bin,
            direct_bin,
            host_dir,
            stream_bin,
        }
    }
}

pub(super) fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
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

pub fn local_rfc1918_ipv4s() -> Vec<Ipv4Addr> {
    let mut addrs = Vec::new();
    let Ok(out) = Command::new("ifconfig").output() else {
        return addrs;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("inet ") {
            if let Some(ip_str) = rest.split_whitespace().next() {
                if let Ok(ip) = ip_str.parse::<Ipv4Addr>() {
                    if !ip.is_loopback() && is_local_hint_ipv4(ip) && !addrs.contains(&ip) {
                        addrs.push(ip);
                    }
                }
            }
        }
    }
    addrs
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
