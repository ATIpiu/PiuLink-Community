# PiuLink Windows Rust Host

`piulink-stream-host.exe` 是 PiuLink 的纯 Rust Windows 串流 Host，与系统服务 `piulink-stream-service.exe`（Windows 服务名 `PiuLinkRustStream`）配合运行。它处理原生客户端的发现、双向 TLS、设备授权、加密 RTSP、音视频采集编码、控制输入与外设转发。

- 默认从 `host.conf` 读取 `address_family` 和 `bind_address`（默认 IPv4，设为 `both` 可同时监听 IPv4 与 IPv6）。
- 管理接口仅监听本机回环地址，并使用 Host TLS 证书与本机管理凭据。
- 非回环监听强制启用设备授权和独占显示准备，并通过 Windows DNS-SD 发布局域网发现记录（默认回退名称为 `PiuLink`）。
- 桌面会话支持 AVC、HEVC 与 AV1 SDR 编码，并支持共享采集纹理池及 `/resume` 续连。
- UPnP 端口映射描述统一使用 `PiuLink - <服务>`。

## 编译与测试

在仓库根目录打开 PowerShell，构建需要 Rust stable 和 Visual Studio C++ x64 构建工具：

```powershell
cargo test --locked --manifest-path engines/rust/host/Cargo.toml
cargo build --release --locked --bins --manifest-path engines/rust/host/Cargo.toml
```

如需在本机进行独立开发目录调试，可使用以下工具脚本：

- `Import-WindowsHostProfile.ps1`：将既有 Host 证书、私钥与配对数据库迁入受保护的本地配置目录（仅在需要从旧安装迁移时使用）。
- `Stage-WindowsDevelopmentHost.ps1`：将 `piulink-stream-host.exe`、`piulink-stream-service.exe`、FFmpeg/Opus 及可选的编解码器/驱动安装包暂存为开发目录。

## 外设与麦克风

- 打包 ViGEmBus 驱动安装功能时，向暂存脚本传入 `-ViGEmBusInstaller`。
- USB/IP 麦克风和原生 DualSense 由 `native/usb-devices` 编译的 `piulink_usb_devices.dll` 支持，依托本机启用的 usbip-win2 控制器。
- 已配对客户端通过 HTTPS `/serverinfo` 的 `PiuLinkGamepadModes` 读取手柄能力；打开麦克风时在已配对 TLS 连接上向 `GET /v1/microphone` 发送会话租约及 `X-PiuLink-Microphone-Backend: usbip`，确认 HTTP 101 后传输 16 kHz / 16-bit 单声道 PCM（Host 转换为 UAC1 48 kHz 单声道）。

## 正式打包

Windows 整合版的完整组装、安装与升级入口见 [Windows 整合版](../../../apps/windows-suite/README.md)。
