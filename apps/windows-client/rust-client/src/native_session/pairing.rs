use super::Endpoint;
use std::{
    env,
    io::{self, Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const CAPABILITY_TIMEOUT: Duration = Duration::from_secs(5);
const PAIR_TIMEOUT: Duration = Duration::from_secs(65);
const HELP_LIMIT: u64 = 64 * 1024;

pub(crate) enum NativePair {
    Paired,
    Cancelled,
    Unsupported,
}

pub(crate) fn pair(address: &str, pin: &str, cancelled: &AtomicBool) -> Result<NativePair, String> {
    if cancelled.load(Ordering::Acquire) {
        return Ok(NativePair::Cancelled);
    }
    if pin.len() != 4 || !pin.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("配对 PIN 必须是四位数字。".into());
    }

    let endpoint = Endpoint::parse(address)?;
    let Some(engine) = find_player() else {
        return Ok(NativePair::Unsupported);
    };
    if portable_player(&engine) {
        return Err("便携 Qt 配置不受当前客户端支持，请使用完整安装包。".into());
    }
    match supports_private_pin(&engine, cancelled)? {
        None => return Ok(NativePair::Cancelled),
        Some(false) => return Ok(NativePair::Unsupported),
        Some(true) if cancelled.load(Ordering::Acquire) => return Ok(NativePair::Cancelled),
        Some(true) => {}
    }

    let mut process = engine_command(&engine)
        .args(["pair", "--pin-stdin", &endpoint.moonlight_target()])
        .stdin(Stdio::piped())
        .spawn()
        .map(ChildGuard)
        .map_err(|_| "无法启动 PiuLink 配对组件。")?;
    {
        let mut input = process.0.stdin.take().ok_or("无法建立配对 PIN 通道。")?;
        input
            .write_all(pin.as_bytes())
            .map_err(|_| "配对组件未接收 PIN。")?;
    }
    match process.wait(cancelled, PAIR_TIMEOUT, "等待 Host 配对超时。")? {
        Some(exit) if exit.success() => Ok(NativePair::Paired),
        Some(_) => Err("配对失败。请确认对方已输入本次 PIN，然后重试。".into()),
        None => Ok(NativePair::Cancelled),
    }
}

pub(super) fn find_player() -> Option<PathBuf> {
    let configured = env::var_os("PIULINK_MOONLIGHT_QT_EXE_PATH").map(PathBuf::from);
    let packaged = env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|path| path.join("moonlight-qt")));
    configured
        .into_iter()
        .chain(packaged.iter().flat_map(|root| {
            [
                root.join("PiuLink-Stream.exe"),
                root.join("PiuLink-Moonlight.exe"),
            ]
        }))
        .find(|path| path.is_file())
        .and_then(|path| std::path::absolute(path).ok())
}

pub(super) fn portable_player(player: &Path) -> bool {
    player
        .parent()
        .is_some_and(|path| path.join("portable.dat").is_file())
}

fn engine_command(engine: &Path) -> Command {
    let mut command = Command::new(engine);
    if let Some(parent) = engine.parent() {
        command.current_dir(parent);
    }
    command
        .env("PIULINK_QT_HEADLESS", "1")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn supports_private_pin(engine: &Path, cancelled: &AtomicBool) -> Result<Option<bool>, String> {
    let mut process = engine_command(engine)
        .args(["pair", "--help"])
        .stdout(Stdio::piped())
        .spawn()
        .map(ChildGuard)
        .map_err(|_| "无法启动 PiuLink 配对组件。")?;
    let mut output = process.0.stdout.take().ok_or("无法检查配对组件版本。")?;
    let reader = thread::spawn(move || -> io::Result<bool> {
        let mut bytes = Vec::new();
        output.by_ref().take(HELP_LIMIT).read_to_end(&mut bytes)?;
        Ok(bytes
            .windows(b"--pin-stdin".len())
            .any(|window| window == b"--pin-stdin"))
    });
    let status = process.wait(cancelled, CAPABILITY_TIMEOUT, "检查配对组件版本超时。");
    drop(process);
    match status? {
        None => Ok(None),
        Some(exit) if !exit.success() => Ok(Some(false)),
        Some(_) => reader
            .join()
            .map_err(|_| "无法检查配对组件版本。")?
            .map(Some)
            .map_err(|_| "无法读取配对组件版本。".into()),
    }
}

struct ChildGuard(Child);

impl ChildGuard {
    fn wait(
        &mut self,
        cancelled: &AtomicBool,
        timeout: Duration,
        timeout_message: &str,
    ) -> Result<Option<ExitStatus>, String> {
        let deadline = Instant::now() + timeout;
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Ok(None);
            }
            if let Some(exit) = self.0.try_wait().map_err(|_| "无法检查配对组件状态。")?
            {
                return Ok(Some(exit));
            }
            if Instant::now() >= deadline {
                return Err(timeout_message.into());
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None) | Err(_)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
