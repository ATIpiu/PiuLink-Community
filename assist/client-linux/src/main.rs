use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static MESHAGENT_BYTES: &[u8] = include_bytes!("../assets/meshagent-linux-x64");
static MSH_BYTES: &[u8] = include_bytes!("../assets/piulink-agent.msh");

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

const SIGHUP: i32 = 1;
const SIGINT: i32 = 2;
const SIGTERM: i32 = 15;

extern "C" {
    fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    fn geteuid() -> u32;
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

impl TempSession {
    fn start() -> Result<Self, String> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let pid = std::process::id();
        let temp_dir = env::temp_dir().join(format!("PiuLinkAssist-{pid}-{stamp:x}"));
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

        Ok(Self { child, temp_dir })
    }

    fn cleanup(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.temp_dir);
    }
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
    let mut ticks: u32 = 0;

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

        if !announced && ticks >= 12 {
            announced = true;
            println!("✓ 通道已就绪并已授权。请告知协助人员本机名称「{host}」。");
            println!("  随时按 Ctrl+C 即可立即断开并退出。");
        }

        ticks = ticks.saturating_add(1);
        thread::sleep(Duration::from_millis(250));
    }

    println!("\n正在断开协助通道并清理临时文件...");
    session.cleanup();
    println!("已断开并清理完成。");
}
