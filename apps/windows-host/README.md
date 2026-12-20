# PiuLink Host for Windows（纯 Rust）

`apps/windows-host/rust-host` 是 **PiuLink Windows 被控端**的纯 Rust 实现，与核心库 `crates/piulink-host-core` 及统一纯 Rust 串流引擎 `piulink-stream-host`（`engines/rust/host`，Windows 服务名 `PiuLinkRustStream`）直接协作。

> **架构说明**：Windows Host 已全面切换为纯 Rust，不再依赖 `.NET 8` 运行时，也不再捆绑、安装或通过 REST API 控制 Sunshine。面向用户的日常安装推荐使用 [Windows 整合版](../windows-suite/README.md)。

## 主要产物

由 `apps/windows-host/rust-host/Cargo.toml` 构建：

- `piulink-host-app`：Host 桌面应用（共享 `crates/piulink-matte-ui` 界面）
- `piulink-host`：命令行工具（诊断、配对/授权管理、服务控制与状态查询）
- `piulink-share-target`：Windows Share Target 桥接程序
- `piulink-restore-bundle`：整合包恢复辅助程序

## 核心能力

- **纯 Rust 串流与控制**：默认 HTTP 基准端口 `48989`（HTTPS `48984`、RTSP `49010`），Companion 设备授权服务 `TCP 48011`（mTLS/访问密码与本机审批），文件传输服务 `TCP 48012`。
- **身份与安全**：支持公网直连一次性恢复码、设备信任与撤销、独立端口配置及 P2P 直连邀请。
- **显示与恢复**：依托 `crates/piulink-host-core` 管理物理屏与虚拟显示器（VDD）枚举、独占串流目标切换及断线后窗口布局恢复。
- **网络与工具**：Tailscale 状态探测与偏好设置、Wake-on-LAN 网卡与唤醒状态检查、诊断导出。
- **旧服务冲突保护**：若本机存在独立安装的旧版 `SunshineService` 并占用端口，Rust Host 会在诊断中提示冲突并安全等待，不会删除其配置。

## 构建与验证

构建 Host 二进制（复用 `PIULINK_RUST_CACHE_ROOT` 缓存）：

```powershell
cargo build --release --manifest-path apps/windows-host/rust-host/Cargo.toml
cargo build --release --manifest-path engines/rust/host/Cargo.toml
```

运行核心库单元测试：

```powershell
cargo test -p piulink-host-core
```

独立 Host MSI / 整合包构建入口：

- 整合安装与验收：[apps/windows-suite/README.md](../windows-suite/README.md)
- Microsoft Store MSIX 说明：[installers/store/README.md](installers/store/README.md)
- 虚拟麦克风驱动说明：[audio-driver/README.md](audio-driver/README.md)
- 虚拟显示驱动说明：[display-driver/README.md](display-driver/README.md)
- 命令行说明：[docs/CLI.md](../../docs/CLI.md)
