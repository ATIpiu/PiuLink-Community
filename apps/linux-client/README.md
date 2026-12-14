# PiuLink Linux 整合端客户端（Pure Rust）

Linux 平台统一提供**单一纯 Rust 整合端**（`piulink-suite`），不再区分独立控制端与独立被控端。本目录 `apps/linux-client/rust-client` 提供整合端的桌面 GUI（`piulink-linux-client`）与命令行工具（`piulink-linux`），零 Qt、零 .NET、零 Python、零 `pkg-config` / `-dev` 编译依赖。

## 架构特点

- **纯 Rust 动态加载原生窗口**：运行时通过 `libc::dlopen` 加载系统已有的 `libgtk-3.so.0` 与 `libwebkit2gtk-4.1.so.0`，在 Wayland / X11 原生渲染 PiuLink 共享的 Matte Glass UI（`crates/piulink-matte-ui`），无需任何 C 开发头文件。
- **双端统一界面**：
  - **我的设备**：主机管理、邀请链接 P2P 解析与保存、首次连接「授权并连接（Authorize & Connect）」、远端屏幕查询、远端应用列表与多窗口串流（调用 `piulink-linux-player`）、Wake-on-LAN。
  - **本机被控端**：内置控制本机 `piulink-linux-host` 服务启停、`desktop`/`niri`/`headless` 模式切换、远程邀请链接管理、4 位配对 PIN 批准与待批准 SSH 请求管理。
  - **SSH 终端 / 文件传输 / 串流设置 / 诊断与更新**：全功能覆盖，支持浅色/深色主题与中英文切换。

## 构建与测试

```sh
cd apps/linux-client/rust-client
cargo build --release
cargo test
```

## 常用命令

```sh
# 启动统一 Matte Glass 桌面端
piulink-linux-client

# 自动化真机 GUI 冒烟验证（打开真实窗口、完成 WebKit2GTK <-> Rust IPC 校验后自动退出）
piulink-linux-client --smoke-gui

# CLI 操作示例
piulink-linux hosts --json
piulink-linux local-host status
piulink-linux probe 127.0.0.1
piulink-linux displays 127.0.0.1
piulink-linux diagnose
```
