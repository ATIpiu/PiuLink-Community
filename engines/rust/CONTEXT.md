# Module Context

上级上下文：../../AGENTS.md

维护规则：
修改本文件后，必须检查上级上下文中对本模块的职责、路径、边界和引用是否仍然准确。
如果仍然准确，不修改上级；如果已经失真，只修改受影响部分，并继续向上检查直到根 AGENTS.md。

## 模块职责

统一纯 Rust 跨平台串流引擎、音视频编解码/传输核心、P2P 直连隧道与各端原生引擎适配器（GPL-3.0-only）。

## 关键目录与入口

- `host/`：Windows 纯 Rust Host、系统服务与运行时打包 → [README](host/README.md)
- `client-engine/`、`client-core/`：跨平台统一客户端串流引擎与核心协议
- `tunnel/`：跨平台 P2P 直连隧道与 ICE 打洞（`piulink-tunnel`） → [README](tunnel/README.md)
- `web-session/`：浏览器 WebRTC 直连会话服务
- `apple-app/`：macOS / iOS 原生应用 Rust 核心
- `src/`：实时编码码率控制与传输核心
- `integration/`：跨端桥接与播放器
  - `wire/`：封包、FEC、缓冲、输入与音视频收发
  - `portable/`：桌面与移动接收端共用静态库（独立 workspace）
  - `android-core/`、`android/`：Android JNI 适配
  - `macos-host/`：macOS ScreenCaptureKit / VideoToolbox / CoreAudio Host（独立 workspace） → [README](integration/macos-host/README.md)
  - `windows-player/`、`macos-player/`、`linux-player/`：桌面端原生播放器

## 局部规则与边界

- 仅负责引擎、协议与平台底层适配；UI 壳与安装包归 [apps/CONTEXT.md](../../apps/CONTEXT.md)，纯共享业务逻辑与设置模型归 [crates/CONTEXT.md](../../crates/CONTEXT.md)。
- 根 `Cargo.toml` 排除了 `integration/macos-host`、`integration/macos-player`、`integration/portable`，需按其独立 workspace 构建和测试。
- 许可证与第三方声明遵循 `LICENSE.txt` 与 [THIRD_PARTY_NOTICES.md](../../compliance/THIRD_PARTY_NOTICES.md)。

## 局部命令

```sh
cargo test --locked --manifest-path engines/rust/Cargo.toml
cargo test --locked --manifest-path engines/rust/host/Cargo.toml
cargo test --locked --manifest-path engines/rust/integration/wire/Cargo.toml
cargo test --locked --manifest-path engines/rust/integration/portable/Cargo.toml
```

## 下一级上下文

- 引擎总览与 Android/iOS 目标说明：[README.md](README.md)
- 串流迁移背景：[docs/rust-stream-migration.md](../../docs/rust-stream-migration.md)
- 直连与打洞设计：[docs/rendezvous.md](../../docs/rendezvous.md) · [docs/invitation-access-design.md](../../docs/invitation-access-design.md)
