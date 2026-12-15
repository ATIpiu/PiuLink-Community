# 为 PiuLink 贡献代码

Windows、macOS、Linux、Android 和 iOS 的全端纯 Rust 开发以 `ATIpiu/PiuLink-Community` 的 `main` 为共同基线。开工前更新 `origin/main`，各任务从同一提交建立分支和工作树，PR 合回 `main`。查旧功能分支时，先比较 `origin/main...<分支>`，再移植仍需要的提交。

| 任务 | 代码与构建入口 |
| --- | --- |
| Windows 整合版（Host / Client） | `apps/windows-client/`、`apps/windows-suite/`、`crates/piulink-host-core/` 与 `engines/rust/host/`。见 [Windows 整合版说明](apps/windows-suite/README.md) 与 [Host 开发入口](engines/rust/host/README.md)。 |
| macOS 整合版 | `apps/macos-client/` 与 `engines/rust/integration/macos-host/`。纯 Rust 构建与签名见 [macOS 说明](apps/macos-client/README.md) 与 [本地安装指南](docs/MACOS_LOCAL_INSTALL.md)。 |
| Linux 整合版 | `apps/linux-suite/`、`apps/linux-client/` 与 `apps/linux-host/`。单包纯 Rust DEB 构建见 [Linux 整合版说明](apps/linux-suite/README.md)。 |
| Android | `piulink-android/` 与 `engines/rust/integration/android-core/`。用 Gradle 的 `nonRootRelease` 验证 JNI 和 Rust 原生库集成。见 [Android 源码说明](apps/android/ANDROID_REPOSITORY.md)。 |
| iOS / iPadOS | `apps/ios-client/` 与 `engines/rust/integration/portable/`。见 [iOS 构建说明](apps/ios-client/README.md)。 |

并行修改涉及共享协议（`engines/rust/client-engine/`、`crates/piulink-host-core/`、`engines/rust/tunnel/` 或 C ABI）时，由同一工作树提交共享改动，相关端基于该提交验证。PR 记录受影响的平台和实际通过的检查。涉及串流行为时，验收覆盖已配对设备的首帧、音频、输入、断开和重连。见 [开发与验证](docs/DEVELOPMENT.md) 与 [Rust 迁移与验证](docs/rust-stream-migration.md)。

旧版本可在 [历史分支](https://github.com/ATIpiu/PiuLink-Community/tree/history/pre-rust-main-20261127) 查阅。
