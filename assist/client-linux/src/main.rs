use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

static MESHAGENT_BYTES: &[u8] = include_bytes!("../assets/meshagent-linux-x64");
static MSH_BYTES: &[u8] = include_bytes!("../assets/piulink-agent.msh");

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

const SIGHUP: i32 = 1;
const SIGINT: i32 = 2;
const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;

extern "C" {
    fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    fn geteuid() -> u32;
    fn kill(pid: i32, sig: i32) -> i32;
}

extern "C" fn handle_stop_signal(_sig: i32) {
    STOP_REQUESTED.store(true, Ordering::SeqCst);
}

fn install_signal_handlers() {
    unsafe {
        signal(SIGINT, handle_stop_signal);
        signal(SIGTERM, handle_stop_signal);
        signal(SIGHUP, handle_stop_signal);
    }
}

fn machine_name() -> String {
    if let Ok(name) = fs::read_to_string("/etc/hostname") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    env::var("HOSTNAME")
        .or_else(|_| env::var("USER"))
        .unwrap_or_else(|_| "Linux".to_string())
}

fn is_root() -> bool {
    unsafe { geteuid() == 0 }
}

struct TempSession {
    child: Child,
    temp_dir: PathBuf,
}

fn random_hex_16() -> Result<String, String> {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    let mut f = fs::File::open("/dev/urandom")
        .map_err(|e| format!("无法打开 /dev/urandom：{e}"))?;
    f.read_exact(&mut bytes)
        .map_err(|e| format!("无法生成随机目录名：{e}"))?;
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

impl TempSession {
    fn start() -> Result<Self, String> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

        let nonce = random_hex_16()?;
        let temp_dir = env::temp_dir().join(format!("PiuLinkAssist-{nonce}"));
        // Atomic exclusive mkdir with 0o700 prevents /tmp pre-creation and symlink races.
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

        Ok(Self { child, temp_dir })
    }

    fn cleanup(&mut self) {
        let pid = self.child.id() as i32;
        if pid > 0 {
            unsafe {
                let _ = kill(-pid, SIGKILL);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.temp_dir);
    }
}

fn collect_proc_tree_pids(root_pid: u32) -> HashSet<u32> {
    let mut pids = HashSet::new();
    let mut queue = vec![root_pid];
    while let Some(pid) = queue.pop() {
        if !pids.insert(pid) {
            continue;
        }
        let task_dir = format!("/proc/{pid}/task");
        if let Ok(entries) = fs::read_dir(&task_dir) {
            for entry in entries.flatten() {
                let children_path = entry.path().join("children");
                if let Ok(content) = fs::read_to_string(children_path) {
                    for tok in content.split_whitespace() {
                        if let Ok(cpid) = tok.parse::<u32>() {
                            if !pids.contains(&cpid) {
                                queue.push(cpid);
                            }
                        }
                    }
                }
            }
        }
    }
    pids
}

fn proc_net_has_established_inode(path: &str, inodes: &HashSet<String>, is_v6: bool) -> bool {
    let Ok(content) = fs::read_to_string(path) else {
        return false;
    };
    for line in content.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() <= 9 {
            continue;
        }
        // st == "01" means TCP_ESTABLISHED
        if cols[3] != "01" {
            continue;
        }
        let inode = cols[9];
        if !inodes.contains(inode) {
            continue;
        }
        let remote_hex = cols[2].split(':').next().unwrap_or("");
        let is_zero_or_loopback = if is_v6 {
            remote_hex == "00000000000000000000000000000000"
                || remote_hex == "00000000000000000000000001000000"
        } else {
            remote_hex == "00000000" || remote_hex == "0100007F"
        };
        if !is_zero_or_loopback {
            return true;
        }
    }
    false
}

fn has_established_remote_tcp(root_pid: u32) -> bool {
    let pids = collect_proc_tree_pids(root_pid);
    let mut inodes = HashSet::new();
    for pid in pids {
        let fd_dir = format!("/proc/{pid}/fd");
        if let Ok(entries) = fs::read_dir(&fd_dir) {
            for entry in entries.flatten() {
                if let Ok(target) = fs::read_link(entry.path()) {
                    let s = target.to_string_lossy();
                    if let Some(rest) = s.strip_prefix("socket:[").and_then(|r| r.strip_suffix(']')) {
                        inodes.insert(rest.to_string());
                    }
                }
            }
        }
    }
    if inodes.is_empty() {
        return false;
    }
    proc_net_has_established_inode("/proc/net/tcp", &inodes, false)
        || proc_net_has_established_inode("/proc/net/tcp6", &inodes, true)
}

impl Drop for TempSession {
    fn drop(&mut self) {
        self.cleanup();
    }
}

fn print_banner(host: &str, root: bool) {
    let priv_label = if root {
        "root 权限（可修改系统服务与网络配置）"
    } else {
        "当前用户权限（如需排查系统服务可用 sudo 运行）"
    };
    println!("============================================================");
    println!("  PiuLink 远程诊断助手  v0.1.0  (Linux x64 · TLS 1.3 · 零驻留)");
    println!("============================================================");
    println!("  本机名称: {host}");
    println!("  运行权限: {priv_label}");
    println!();
    println!("  安全与授权说明：");
    println!("  1. 仅在本次运行期间建立独立临时协助通道，不安装后台服务。");
    println!("  2. 远程终端可查看系统与网络日志并协助排查故障。");
    println!("  3. 按 Ctrl+C 或关闭终端后，通道立即断开并自动清除临时文件。");
    println!("============================================================");
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("PiuLink 远程诊断助手 v0.1.0 (Linux x64)");
        println!("用法: PiuLink-RemoteAssist [--start | -y]");
        println!("  --start, -y   跳过确认直接建立临时协助通道");
        println!("  --version, -V 显示版本信息");
        return;
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("PiuLink-RemoteAssist 0.1.0 (linux-x64)");
        return;
    }

    let auto_start = args.iter().any(|a| a == "--start" || a == "-y");
    let host = machine_name();
    let root = is_root();

    install_signal_handlers();
    print_banner(&host, root);

    if !auto_start {
        print!("\n按 Enter 开始远程协助（输入 q 后回车取消）: ");
        let _ = io::stdout().flush();
        let mut line = String::new();
        match io::stdin().lock().read_line(&mut line) {
            Ok(0) => {
                println!("\n未检测到确认输入，已取消。");
                return;
            }
            Ok(_) => {
                let trimmed = line.trim().to_ascii_lowercase();
                if trimmed == "q" || trimmed == "quit" || trimmed == "n" || trimmed == "no" {
                    println!("已取消远程协助。");
                    return;
                }
            }
            Err(_) => {
                println!("\n读取输入失败，已取消。");
                return;
            }
        }
    }

    println!("\n正在建立加密协助通道...");
    let mut session = match TempSession::start() {
        Ok(s) => s,
        Err(err) => {
            eprintln!("启动失败：{err}");
            std::process::exit(1);
        }
    };

    let mut announced = false;
    let child_pid = session.child.id();

    while !STOP_REQUESTED.load(Ordering::SeqCst) {
        match session.child.try_wait() {
            Ok(Some(status)) => {
                let code = status.code().unwrap_or(-1);
                println!("\n协助通道已结束（退出码：{code}），临时文件已清理。");
                return;
            }
            Ok(None) => {}
            Err(err) => {
                eprintln!("\n监控协助通道失败：{err}");
                break;
            }
        }

        if !announced && has_established_remote_tcp(child_pid) {
            announced = true;
            println!("✓ 通道已就绪并已授权。请告知协助人员本机名称「{host}」。");
            println!("  随时按 Ctrl+C 即可立即断开并退出。");
        }

        thread::sleep(Duration::from_millis(250));
    }

    println!("\n正在断开协助通道并清理临时文件...");
    session.cleanup();
    println!("已断开并清理完成。");
}
