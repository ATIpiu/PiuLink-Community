# PiuLink Windows Rust Host 开发入口

`piulink-stream-host.exe` 是一个独立的 Windows 回环测试程序。它接受原生客户端的主机信息查询和 PIN 配对，保存配对证书，并通过双向 TLS 提供 Desktop 应用列表。直接向这个进程请求启动或恢复串流会得到协议状态码 503。当前能输出画面和声音的 Windows 引擎仍是 `../integration/sunshine` 下的 Rust 与 Sunshine 混合实现。

## 编译与启动

在仓库根目录打开 PowerShell。构建需要 Rust stable 和 Visual Studio C++ x64 构建工具。

```powershell
cargo test --locked --manifest-path engines/rust/host/Cargo.toml
cargo build --release --locked --manifest-path engines/rust/host/Cargo.toml
```

首次开发用一个新建的、只供当前 Windows 用户使用的测试目录。目录内需要 PEM 格式的 RSA 主机私钥 `host-key.pem` 和对应证书 `host.pem`。例如，在已配置 OpenSSL 的开发终端中运行以下命令。保留这个目录即可在重启后沿用同一个身份。

```powershell
$profileDir = Join-Path $env:LOCALAPPDATA ("PiuLink-Rust-Dev-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $profileDir | Out-Null
openssl req -x509 -newkey rsa:2048 -nodes -sha256 -days 30 -subj "/CN=PiuLink-Dev" -keyout "$profileDir/host-key.pem" -out "$profileDir/host.pem"
.\engines\rust\host\target\release\piulink-stream-host.exe $profileDir 49889 PiuLink-Dev
```

在本机原生客户端连接 `127.0.0.1:49889`。Host 控制台出现配对请求后，在同一控制台输入请求 UUID、一个空格和客户端显示的四位 PIN。程序把受信任的客户端记录在 `state.json` 中，并在 HTTPS 端口 49884 校验客户端证书。每个开发进程独占其配置目录。

## 已验证的边界

Windows 原生客户端通过了新 PIN 配对，错误 PIN 未产生配对记录。隔离测试也验证了匿名请求无法获取应用列表。测试客户端显式固定经核对的 Host 证书后，在独立 Rust 进程重启前后均能列出 Desktop。该版本 Qt 命令行客户端在该测试环境下自动保存 Host 证书仍有问题。

串流测试先停止独立 Rust 进程，再由隔离的 Windows 混合引擎读取相同的主机身份和配对状态。AVC 和 HEVC 两次会话都收到了音频包，客户端解码出的四次灰阶变化均与桌面源画面吻合。独立进程的会话启动、捕获到网络发送以及断线恢复仍待接入。
