use std::fs;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const SIGKILL: i32 = 9;

static MESHAGENT_BYTES: &[u8] = include_bytes!("../assets/meshagent-mac-universal");
static MSH_BYTES: &[u8] = include_bytes!("../assets/piulink-agent.msh");

extern "C" {
    fn piulink_ui_on_connected(gen: u64);
    fn piulink_ui_on_exited(gen: u64, code: i32);
    fn kill(pid: i32, sig: i32) -> i32;
}

fn has_established_remote_tcp(pid: u32) -> bool {
    let Ok(out) = Command::new("/usr/sbin/lsof")
        .args([
            "-nP",
            "-a",
            "-p",
            &pid.to_string(),
            "-iTCP",
            "-sTCP:ESTABLISHED",
        ])
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().skip(1).any(|line| {
        if let Some((_, remote)) = line.split_once("->") {
            let host = remote.trim();
            !host.starts_with("127.0.0.1:") && !host.starts_with("[::1]:")
        } else {
            false
        }
    })
}

#[derive(Default)]
struct Inner {
    child: Option<Child>,
    temp_dir: Option<PathBuf>,
    generation: u64,
}

pub struct MacAgentController {
    inner: Arc<Mutex<Inner>>,
}

impl MacAgentController {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner::default())),
        }
    }

    pub fn machine_name() -> String {
        if let Ok(out) = Command::new("scutil").args(["--get", "ComputerName"]).output() {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return s;
                }
            }
        }
        std::env::var("HOSTNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "Mac".to_string())
    }

    pub fn start(&self) -> Result<u64, String> {
        use std::io::{Read, Write};
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

        self.cleanup();

        let mut rnd = [0u8; 16];
        let mut urandom = fs::File::open("/dev/urandom")
            .map_err(|e| format!("无法打开 /dev/urandom：{e}"))?;
        urandom
            .read_exact(&mut rnd)
            .map_err(|e| format!("无法生成随机目录名：{e}"))?;
        let mut nonce = String::with_capacity(32);
        for b in rnd {
            use std::fmt::Write as _;
            let _ = write!(&mut nonce, "{b:02x}");
        }
        let temp_dir = std::env::temp_dir().join(format!("PiuLinkAssist-{nonce}"));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&temp_dir)
            .map_err(|e| format!("无法创建受保护的临时目录：{e}"))?;

        let agent_path = temp_dir.join("piulink-agent");
        let msh_path = temp_dir.join("piulink-agent.msh");

        let write_agent = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&agent_path)
            .and_then(|mut f| f.write_all(MESHAGENT_BYTES));
        if let Err(e) = write_agent {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("无法写入临时协助组件：{e}"));
        }
        let write_msh = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&msh_path)
            .and_then(|mut f| f.write_all(MSH_BYTES));
        if let Err(e) = write_msh {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("无法写入临时通道配置：{e}"));
        }

        let child = Command::new(&agent_path)
            .arg("connect")
            .current_dir(&temp_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|e| {
                let _ = fs::remove_dir_all(&temp_dir);
                format!("无法启动底层协助通道：{e}")
            })?;

        let child_pid = child.id();
        let gen = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.generation = guard.generation.wrapping_add(1);
            guard.child = Some(child);
            guard.temp_dir = Some(temp_dir);
            guard.generation
        };

        let inner_ref = Arc::clone(&self.inner);
        thread::spawn(move || {
            let mut connected_announced = false;
            loop {
                thread::sleep(Duration::from_millis(250));
                let mut guard = inner_ref.lock().unwrap_or_else(|e| e.into_inner());
                if guard.generation != gen {
                    return;
                }
                if let Some(c) = guard.child.as_mut() {
                    match c.try_wait() {
                        Ok(Some(status)) => {
                            let code = status.code().unwrap_or(-1);
                            guard.child = None;
                            if let Some(dir) = guard.temp_dir.take() {
                                let _ = fs::remove_dir_all(dir);
                            }
                            drop(guard);
                            unsafe { piulink_ui_on_exited(gen, code) };
                            return;
                        }
                        Ok(None) => {
                            if !connected_announced {
                                drop(guard);
                                if has_established_remote_tcp(child_pid) {
                                    let guard = inner_ref.lock().unwrap_or_else(|e| e.into_inner());
                                    if guard.generation != gen || guard.child.is_none() {
                                        return;
                                    }
                                    drop(guard);
                                    connected_announced = true;
                                    unsafe { piulink_ui_on_connected(gen) };
                                }
                            }
                        }
                        Err(_) => {
                            guard.child = None;
                            if let Some(dir) = guard.temp_dir.take() {
                                let _ = fs::remove_dir_all(dir);
                            }
                            drop(guard);
                            unsafe { piulink_ui_on_exited(gen, -1) };
                            return;
                        }
                    }
                } else {
                    return;
                }
            }
        });

        Ok(gen)
    }

    pub fn cleanup(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.generation = guard.generation.wrapping_add(1);
        if let Some(mut child) = guard.child.take() {
            let pid = child.id() as i32;
            if pid > 0 {
                unsafe {
                    let _ = kill(-pid, SIGKILL);
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(dir) = guard.temp_dir.take() {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

impl Drop for MacAgentController {
    fn drop(&mut self) {
        self.cleanup();
    }
}
