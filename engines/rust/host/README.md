# PiuLink Windows Rust Host 开发入口

`piulink-stream-host.exe` 是一个独立的 Windows 回环测试程序。它接受原生客户端的主机信息查询和 PIN 配对，保存配对证书，并通过双向 TLS 提供 Desktop 应用列表。已配对客户端可通过 HTTPS 启动 Desktop，随后由同一进程协商加密 RTSP、接受控制连接并发送加密 H.264 视频。当前开发入口仅监听 Windows 回环地址，支持单客户端。恢复会话仍返回 503。

## 编译与启动

在仓库根目录打开 PowerShell。视频测试需要支持 ddagrab 与 libx264 的 Windows FFmpeg 程序。构建需要 Rust stable 和 Visual Studio C++ x64 构建工具。

```powershell
cargo test --locked --manifest-path engines/rust/host/Cargo.toml
cargo build --release --locked --manifest-path engines/rust/host/Cargo.toml
```

首次开发用一个新建的、只供当前 Windows 用户使用的测试目录。目录内需要 PEM 格式的 RSA 主机私钥 `host-key.pem` 和对应证书 `host.pem`。例如，在已配置 OpenSSL 的开发终端中运行以下命令。保留这个目录即可在重启后沿用同一个身份。

```powershell
$profileDir = Join-Path $env:LOCALAPPDATA ("PiuLink-Rust-Dev-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $profileDir | Out-Null
openssl req -x509 -newkey rsa:2048 -nodes -sha256 -days 30 -subj "/CN=PiuLink-Dev" -keyout "$profileDir/host-key.pem" -out "$profileDir/host.pem"
$env:PIULINK_FFMPEG = (Get-Command ffmpeg.exe -ErrorAction Stop).Source
.\engines\rust\host\target\release\piulink-stream-host.exe $profileDir 49889 PiuLink-Dev
```

在本机原生客户端连接 `127.0.0.1:49889`。Host 控制台出现配对请求后，在同一控制台输入请求 UUID、一个空格和客户端显示的四位 PIN。程序把受信任的客户端记录在 `state.json` 中，并在 HTTPS 端口 49884 校验客户端证书。每个开发进程独占其配置目录。

## 已验证的边界

Windows 原生客户端通过了新 PIN 配对，错误 PIN 未产生配对记录。隔离测试也验证了匿名请求无法获取应用列表。测试客户端显式固定经核对的 Host 证书后，在独立 Rust 进程重启前后均能列出 Desktop。该版本 Qt 命令行客户端在该测试环境下自动保存 Host 证书仍有问题。

用已配对的 Windows Qt 接收端启动以下命令，地址应与开发进程的端口相同。只要客户端配置目录里有对应 Host 的固定证书和原客户端私钥，重新启动进程后即可继续使用原配对。开发程序从独立目录读取现有配对时，目录内的证书、主机私钥和状态必须来自同一身份。

```powershell
& $receiver stream 127.0.0.1:49889 Desktop --720 --fps 30 --video-codec H.264 --video-decoder software --display-mode windowed --quit-after
```

2026-11-29，Windows 客户端用安装版既有证书和保存的 Host 证书完成回环实播。Rust 处理 OPTIONS、DESCRIBE、三个 SETUP、ANNOUNCE 和 PLAY，再将桌面视频发给客户端。Windows Desktop Duplication 及 libx264 由外部 FFmpeg 进程调用。测试在第二块显示器上读取客户端可见窗口像素，并与第一块显示器上交替出现的黑白色块、客户端的解码帧同时比对。安装目录内的 PiuLink-Stream.exe 也使用原配对做了独立复测。它的可见窗口在副屏呈现黑、白、黑、白，四次中心像素与主屏的源色块一致，退出后 Rust Host 回到空闲。两次预验期间原服务均在运行。

### Sunshine 停服首帧验收

2026-11-29 19:44（北京时间），安装版 Windows 接收端使用原客户端证书与先前固定的 Host 证书，通过 Windows 回环连接独立 Rust Host。启动前、首帧发送后、客户端窗口完成四次黑白变化后三次检查均显示 SunshineService 已停止，旧引擎进程数为零。发现和双向 TLS 端口均由同一个 Rust Host 进程持有。

七个加密 RTSP 请求均返回 200。Rust Host 用 48 个加密视频包发送了 1280×720 H.264 首帧。副屏上的安装版客户端窗口中心像素依次为 #000000、#FFFFFF、#000000、#FFFFFF，与主屏源画面一致。断开后 Rust Host 回到空闲，测试脚本恢复了 SunshineService。

实测 Rust Host 的 SHA-256 为 `6565ffa84906259e1dc19d0c3cd17393a10c07d1c15af52aec756e1094668592`，安装版接收端为 `aedcff9ce7ba8e15c9384b60700b79a6e7f971adbc0ce9f44db245c70902877a`。独立入口的音频、输入、FEC 修复、HDR 桌面灰阶准确性、局域网接入和日常套件集成仍待验证。
