# PiuLink Host for Linux（纯 Rust 整合端被控核心）

`apps/linux-host/rust-host` 是 **PiuLink Linux 单一纯 Rust 整合端** 的被控端守护进程与命令行后端（二进制名 `piulink-linux-host`），与统一纯 Rust 串流引擎 `piulink-stream-host`（`engines/rust/host`）直接协作。

> **架构说明**：Linux 平台已统一为单一整合端（`apps/linux-suite`），不再提供独立宿主包、不再依赖 `.NET 8` 运行时、不再下载或依赖 Sunshine AppImage、不再需要 `libpiulink-x11-input.so` C 编译产物。

## 核心组件

- **`piulink-linux-host`**（`apps/linux-host/rust-host`）：
  - TCP `48011` Companion 服务端（`0x02` 指纹、`0x03` 显示清单、`0x16` `rustls` TLS/mTLS、显示选择与租约、锁屏状态与 GDM/loginctl 解锁、SSH 授权、虚拟麦克风状态）
  - P2P 直连邀请（`invite` / `DirectInviteRunner`）
  - 统一 JSON CLI（供 `piulink-linux-client` Matte Glass GUI「本机被控端」面板与 `piulink-suite` 调度）
  - 内置无 `ffmpeg` CLI 时的纯 Rust / GStreamer / `libopus.so.0` + `libpulse-simple.so.0` 音视频采集回退
- **`piulink-stream-host`**（`engines/rust/host`）：
  - GameStream HTTP/HTTPS/RTSP/ENet/UDP 串流引擎
  - 直接通过 `dlopen("libX11.so.6")` + `dlopen("libXtst.so.6")` 注入键鼠输入（零 `-dev` 头文件依赖），支持 X11/XWayland、Wayland/Niri、DRM 显示探测与 VA-API/GStreamer/FFmpeg 采集编码

## 常用命令（全部支持 `--json` 与 `--data-dir <dir>`）

| 命令 | 说明 |
| --- | --- |
| `piulink-linux-host run` | 启动 `piulink-stream-host` + Companion TCP 48011 + 直连邀请轮询（`piulink-host.service` 入口） |
| `piulink-linux-host serve` | 仅启动 Companion TCP 48011 与直连邀请服务 |
| `piulink-linux-host setup [desktop\|niri\|headless]` | 持久化会话模式并初始化默认 `sunshine.conf` 与 `apps.json` |
| `piulink-linux-host status --json` | 输出主机身份、指纹、端口、会话模式、邀请与已配对设备数 |
| `piulink-linux-host doctor --json` | 诊断 X11/Wayland、PipeWire、VA-API、GStreamer/FFmpeg、输入权限与引擎可用性 |
| `piulink-linux-host displays --json` | 检测 X11/Niri/DRM 显示器并输出 Companion 清单 |
| `piulink-linux-host apps --json` | 查看应用列表（默认含 `Desktop` 与 `Terminal`） |
| `piulink-linux-host peers --json` | 列出已配对设备 |
| `piulink-linux-host pin <4位数字\|status\|clear>` | 管理 4 位配对 PIN 授权 |
| `piulink-linux-host invite [status\|enable\|rotate\|disable]` / `invite-off` | 管理 P2P 直连邀请 |
| `piulink-linux-host invite-service [url\|official]` | 查看或设置信令服务地址 |
| `piulink-linux-host public-direct [on\|off]` | 开关公网直连策略 |
| `piulink-linux-host ssh-pending --json` / `ssh-approve <id> <fp>` | 查看并批准待确认的 OpenSSH 公钥请求 |
| `piulink-linux-host port` / `set-port <default\|1024-65514>` | 查看或修改串流 HTTP 基础端口 |
| `piulink-linux-host headless-size [WxH]` / `gamepad [mode]` / `microphone [on\|off]` | 持久化无头分辨率、手柄模式与虚拟麦克风开关 |
| `piulink-linux-host install-user [--bin-dir <dir>]` | 安装用户级 `piulink-host.service`（纯 Rust，替代旧 shell 脚本） |

## 构建与测试

```sh
# 构建 host 守护进程与串流引擎（零 pkg-config / 零 C -dev 头文件依赖）
cargo build --release --manifest-path apps/linux-host/rust-host/Cargo.toml
cargo build --release --manifest-path engines/rust/host/Cargo.toml

# 运行单元与端到端测试
cargo test --manifest-path apps/linux-host/rust-host/Cargo.toml
```

安装与打包请使用整合端入口 `piulink-suite`（见 `apps/linux-suite/README.md`）：

```sh
piulink-suite install-user --bin-dir <target-release-dir>
piulink-suite setup desktop
systemctl --user enable --now piulink-host.service
piulink-suite doctor
```
