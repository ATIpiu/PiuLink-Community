# Module Context

上级上下文：../AGENTS.md

维护规则：
修改本文件后，必须检查上级上下文中对本模块的职责、路径、边界和引用是否仍然准确。
如果仍然准确，不修改上级；如果已经失真，只修改受影响部分，并继续向上检查直到根 AGENTS.md。

## 模块职责

承载 6 个平台（Windows / macOS / Linux / Android / iOS / HarmonyOS）的客户端、被控端外壳代码与正式安装包构建脚本。

## 关键目录与入口

- **Windows**：
  - `windows-host/`（纯 Rust Host、虚拟显示/音频驱动、MSI）→ [README](windows-host/README.md) · `windows-host/rust-host/Cargo.toml`
  - `windows-client/`（纯 Rust Client、文件传输、安装包）→ [README](windows-client/README.md) · `windows-client/installers/Build-Client.ps1`
  - `windows-suite/`（一体化 WiX Burn 整合安装包）→ [README](windows-suite/README.md) · `windows-suite/Build-WindowsSuite.ps1`
- **macOS**：`macos-client/`（本地编译打包入口 `installers/build-bundle.py`）→ [README](macos-client/README.md) · [本地安装指南](../docs/MACOS_LOCAL_INSTALL.md)
- **Linux**：`linux-client/`、`linux-host/`、`linux-suite/` → [Client README](linux-client/README.md) · [Host README](linux-host/README.md) · [Suite README](linux-suite/README.md)
- **Android**：`android/`（源码位于仓库根 `piulink-android/`）→ [README](android/README.md) · [源码说明](android/ANDROID_REPOSITORY.md)
- **iOS**：`ios-client/`（`prepare.py` 集成）→ [README](ios-client/README.md)
- **HarmonyOS**：`harmony-client/`（ArkTS / overlay 补丁）→ [README](harmony-client/README.md)

## 局部规则与边界

- **Android 主线基线**：`main` 分支仅维护 Android 客户端，不含 Android Host 代码或入口（历史代码归档在 `archive/android-host`）。
- **macOS 构建**：统一在 Mac mini 本地执行 `build-bundle.py` 编译打包，不依赖 GitHub Actions。
- **HarmonyOS 测试**：使用 DevEco Studio 模拟器（如 `x86_64` 模拟器）验证。
- 面向用户的窗口、托盘与文案统一使用 PiuLink 品牌，同时保留上游许可与协议标识。
- 跨平台核心串流代码归 [engines/rust/CONTEXT.md](../engines/rust/CONTEXT.md)，共享 Rust 库归 [crates/CONTEXT.md](../crates/CONTEXT.md)。

## 局部命令

- Windows 打包前先按 [ops/LOCAL_ENV.md](../ops/LOCAL_ENV.md) 前置 `pwsh` / `python` / `cargo` / `cmake` 到 `PATH`。
- 各平台完整打包命令见 [docs/DEVELOPMENT.md](../docs/DEVELOPMENT.md#平台打包) 与 [skills/piulink-release/SKILL.md](../skills/piulink-release/SKILL.md)。
