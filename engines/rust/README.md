# PiuLink Rust 串流引擎

此目录是公开 `main` 的统一纯 Rust 串流引擎源码，后续改动均在本仓库迭代。引擎与适配器以 GPL-3.0-only 发布，参见 `LICENSE.txt` 和仓库的[第三方声明](../../compliance/THIRD_PARTY_NOTICES.md)。

| 目录 | 职责 |
| --- | --- |
| `host` | Windows 纯 Rust 主机、系统服务与运行时打包 |
| `client-engine` / `client-core` | 跨平台统一串流客户端引擎与核心协议逻辑 |
| `tunnel` | 跨平台 P2P 直连隧道与 ICE 打洞（`piulink-tunnel`） |
| `web-session` | 浏览器直连会话服务 |
| `apple-app` | Apple（macOS / iOS）原生应用核心 |
| `integration/wire` | 媒体封包、FEC、缓冲、输入与音视频收发 |
| `integration/portable` | 桌面与移动接收端共用 Rust 静态库 |
| `integration/android-core` · `integration/android` | Android JNI 与原生核心构建适配 |
| `integration/macos-host` | macOS 原生 Rust Host（ScreenCaptureKit / VideoToolbox / CoreAudio） |
| `integration/windows-player` · `macos-player` · `linux-player` | 各桌面端纯 Rust 原生播放器 |
| `src` | 实时编码码率控制及传输核心 |

各平台完整构建与打包入口见[贡献说明](../../CONTRIBUTING.md)与[开发指南](../../docs/DEVELOPMENT.md)。Android 构建前用 `rustup` 添加 `aarch64-linux-android`、`armv7-linux-androideabi`、`i686-linux-android` 和 `x86_64-linux-android` 四个目标；iOS 使用 `apps/ios-client/prepare.py`。

```sh
cargo test --locked --manifest-path engines/rust/Cargo.toml
cargo test --locked --manifest-path engines/rust/host/Cargo.toml
cargo test --locked --manifest-path engines/rust/integration/portable/Cargo.toml
cargo test --locked --manifest-path engines/rust/integration/wire/Cargo.toml
```
