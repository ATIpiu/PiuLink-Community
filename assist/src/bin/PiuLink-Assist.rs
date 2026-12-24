use piulink_assist::{Report, Service, client::*};
use std::io::{Read, Seek, SeekFrom, Write};
fn line() -> Result<String> {
    std::io::stdout().flush()?;
    let mut input = String::new();
    std::io::stdin().read_line(&mut input)?;
    Ok(input.trim().to_owned())
}
fn errors(name: &str) -> Option<u16> {
    let path = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
        .join("PiuLink/RustHost")
        .join(name);
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(32768))).ok()?;
    let mut buf = Vec::new();
    f.take(32768).read_to_end(&mut buf).ok()?;
    let count = String::from_utf8_lossy(&buf)
        .to_ascii_lowercase()
        .lines()
        .filter(|l| {
            ["error", "failed", "失败", "错误"]
                .iter()
                .any(|w| l.contains(w))
        })
        .count();
    Some(u16::try_from(count).unwrap_or(u16::MAX))
}
#[cfg(windows)]
fn collect() -> Report {
    use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};
    let h = RegKey::predef(HKEY_LOCAL_MACHINE);
    let windows_build = h
        .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        .ok()
        .and_then(|k| k.get_value::<String, _>("CurrentBuildNumber").ok())
        .and_then(|v| v.parse().ok());
    let host_version = h
        .open_subkey(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall")
        .ok()
        .and_then(|k| {
            k.enum_keys().flatten().find_map(|name| {
                let sub = k.open_subkey(name).ok()?;
                if sub.get_value::<String, _>("DisplayName").ok()? != "PiuLink Host" {
                    return None;
                }
                let v: String = sub.get_value("DisplayVersion").ok()?;
                let mut parts = [0; 4];
                for (i, p) in v.split('.').enumerate() {
                    *parts.get_mut(i)? = p.parse().ok()?
                }
                Some(parts)
            })
        });
    let stream_service = match std::process::Command::new(r"C:\Windows\System32\sc.exe")
        .args(["query", "PiuLinkRustStream"])
        .output()
    {
        Ok(o) if o.status.code() == Some(1060) => Service::Missing,
        Ok(o) if o.status.success() => match String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter_map(|l| l.split_once(':'))
            .nth(2)
            .and_then(|(_, s)| s.split_whitespace().next())
        {
            Some("4") => Service::Running,
            Some("1") => Service::Stopped,
            _ => Service::Other,
        },
        _ => Service::Other,
    };
    Report {
        windows_build,
        host_version,
        stream_service,
        display_recovery_errors: errors("display-recovery.log"),
        launch_errors: errors("last-launch-error.log"),
    }
}
#[cfg(windows)]
fn run() -> Result<()> {
    println!("PiuLink 远程协助 · 只读诊断 0.1\n仅向可信客服提供连接码。关闭此窗口可取消等待。");
    let mut s = open("user")?;
    let code = read(&mut s)?;
    if code.len() != 8 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err("连接码异常".into());
    }
    println!("连接码 {code}（10 分钟有效）");
    if read(&mut s)? != "owner" {
        return Err("身份异常".into());
    }
    let r = collect();
    let version = r
        .host_version
        .map(|[a, b, c, d]| {
            if d == 0 {
                format!("{a}.{b}.{c}")
            } else {
                format!("{a}.{b}.{c}.{d}")
            }
        })
        .unwrap_or_else(|| "未检测到".into());
    let service = match r.stream_service {
        Service::Running => "运行中",
        Service::Stopped => "已停止",
        Service::Missing => "未安装",
        Service::Other => "未知",
    };
    let count = |n: Option<u16>| {
        n.map(|v| v.to_string())
            .unwrap_or_else(|| "无可用日志".into())
    };
    println!(
        "\n客服 owner 已通过服务器验证，请核对身份。\n\nWindows 构建号    {}\nPiuLink Host      {version}\n串流服务          {service}\n显示恢复错误行    {}\n启动错误行        {}\n\n每份日志仅统计末尾 32 KiB。仅以上摘要经阿里云中继发给客服，无法远程控制。\n120 秒内输入 YES 并回车同意发送，其他输入拒绝。",
        r.windows_build
            .map(|v| v.to_string())
            .unwrap_or_else(|| "未知".into()),
        count(r.display_recovery_errors),
        count(r.launch_errors)
    );
    if line()? != "YES" {
        s.send("deny".into())?;
        println!("已拒绝");
        return Ok(());
    }
    s.send(serde_json::to_string(&r)?.into())?;
    if read(&mut s)? != "sent" {
        return Err("未收到回执".into());
    }
    println!("报告已转发，会话结束。");
    Ok(())
}
#[cfg(windows)]
fn main() {
    if let Err(e) = run() {
        println!("协助已结束或连接失败 {e}")
    }
    println!("回车退出");
    let _ = line();
}
#[cfg(not(windows))]
fn main() {
    panic!("Windows only")
}
