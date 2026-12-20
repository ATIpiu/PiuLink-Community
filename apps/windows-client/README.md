# PiuLink Windows Client（纯 Rust）

PiuLink Client 是原生纯 Rust 的 Windows 控制端，支持已保存与发现的 Host、设备授权与配对、应用启动、嵌入式交互串流、音频播放、显示器切换、编码与码率控制、文件互传、SSH 终端、剪贴板同步以及异常会话恢复。

安装包同时提供命令行工具 `piulink.exe`，用法参见 [CLI 文档](../../docs/CLI.md)。

## 使用概要

通过 [Windows 整合版](../windows-suite/README.md) 安装后，从开始菜单或桌面打开 **PiuLink**：

- **我的设备**：管理已保存电脑，发起桌面/应用串流或文件传输。支持通过直连邀请链接 P2P 打洞接入。
- **允许连接本机**：打开本机被控端授权、访问密码与直连邀请面板。
- **连接设置**：配置单台设备的分辨率、帧率、码率、编码格式、音频及键鼠选项；支持窗口、全屏与无边框全屏模式。
- **串流控制**：窗口模式下点击标题栏「串流控制」或按 `Ctrl+Alt+Shift+O`；全屏下将指针移到顶部中央。支持实时调整分辨率、帧率、码率、切换显示器、静音、性能统计、本地光标与断开连接。相对鼠标模式下按 `Ctrl+Alt+Shift+Z` 释放指针。
- **文件传输**：通过已配对设备的 mTLS 通道收发文件（支持邀请链路），接收文件默认保存于「下载 → PiuLink」。
- **共享文本剪贴板**：在「键盘与鼠标 → 共享文本剪贴板」按主机开关 Unicode 纯文本双向同步（单次上限 32,768 UTF-16 代码单元）。

## 架构

Windows 控制端已全面切换为纯 Rust（不再使用 WPF 或 Qt 接收器）：

- `apps/windows-client/rust-client`：构建控制端桌面应用（Dioxus + `crates/piulink-matte-ui`）与 `piulink.exe` CLI，负责设备存储、配对/授权、应用启动、文件传输、SSH 终端以及 ICE/QUIC 直连邀请路由。
- `engines/rust/client-core`、`engines/rust/tunnel`、`engines/rust/integration/windows-player`：提供纯 Rust RTSP/ENet/RTP/FEC 协议栈、P2P 直连打洞、Opus 音频解码与 Windows 视频渲染播放。
- `apps/windows-client/file-transfer`：独立文件传输协议 crate。

源码许可证：`GPL-3.0-only`。

## 构建与测试

```powershell
# 构建控制端 GUI 与 CLI
cargo build --release --manifest-path apps/windows-client/rust-client/Cargo.toml

# 运行单元测试
cargo test -p piulink-windows-client
```

构建 Windows Client MSI（供整合版打包使用）：

```powershell
dotnet build .\apps\windows-client\installers\PiuLink.Client.Setup -c Release
```

Windows 整合版构建与校验流程见 [apps/windows-suite/README.md](../windows-suite/README.md)。
