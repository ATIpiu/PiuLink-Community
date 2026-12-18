use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static MESHAGENT_BYTES: &[u8] = include_bytes!("../assets/meshagent-mac-universal");
static MSH_BYTES: &[u8] = include_bytes!("../assets/piulink-agent.msh");

extern "C" {
    fn piulink_ui_on_connected(gen: u64);
    fn piulink_ui_on_exited(gen: u64, code: i32);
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
        self.cleanup();

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let pid = std::process::id();
        let temp_dir = std::env::temp_dir().join(format!("PiuLinkAssist-{pid}-{stamp:x}"));
        fs::create_dir_all(&temp_dir).map_err(|e| format!("无法创建临时目录：{e}"))?;

        let agent_path = temp_dir.join("piulink-agent");
        let msh_path = temp_dir.join("piulink-agent.msh");

        if let Err(e) = fs::write(&agent_path, MESHAGENT_BYTES) {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("无法写入临时协助组件：{e}"));
        }
        if let Err(e) = fs::write(&msh_path, MSH_BYTES) {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("无法写入临时通道配置：{e}"));
        }

        if let Err(e) = fs::set_permissions(&agent_path, fs::Permissions::from_mode(0o755)) {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("无法设置可执行权限：{e}"));
        }
        let _ = fs::set_permissions(&msh_path, fs::Permissions::from_mode(0o600));

        let child = Command::new(&agent_path)
            .arg("connect")
            .current_dir(&temp_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                let _ = fs::remove_dir_all(&temp_dir);
                format!("无法启动底层协助通道：{e}")
            })?;

        let gen = {
            let mut guard = self.inner.lock().unwrap();
            guard.generation = guard.generation.wrapping_add(1);
            guard.child = Some(child);
            guard.temp_dir = Some(temp_dir);
            guard.generation
        };

        let inner_ref = Arc::clone(&self.inner);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(3200));
            let still_running = {
                let mut guard = inner_ref.lock().unwrap();
                if guard.generation != gen {
                    return;
                }
                match guard.child.as_mut() {
                    Some(c) => matches!(c.try_wait(), Ok(None)),
                    None => false,
                }
            };
            if still_running {
                unsafe { piulink_ui_on_connected(gen) };
            }

            loop {
                thread::sleep(Duration::from_millis(250));
                let mut guard = inner_ref.lock().unwrap();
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
                        Ok(None) => {}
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
        let mut guard = self.inner.lock().unwrap();
        guard.generation = guard.generation.wrapping_add(1);
        if let Some(mut child) = guard.child.take() {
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
