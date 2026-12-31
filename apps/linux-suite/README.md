# PiuLink Linux 整合端（Pure Rust）

Linux 平台仅发布**单一纯 Rust 整合端**（应用名称 `PiuLink`，安装包 `piulink-suite_<version>_amd64.deb`），不再拆分独立控制端或独立被控端发行包。

整合包内置全部纯 Rust 组件，**不依赖 .NET、Qt、Sunshine AppImage 或任何 C `-dev` 编译头文件**：

| 二进制 | 职责 |
| --- | --- |
| `piulink-linux-client` | PiuLink 整合端桌面界面（Matte Glass UI，运行时 `dlopen` GTK3 / WebKit2GTK） |
| `piulink-linux-player` | 纯 Rust 串流接收与解码播放器（运行时 `dlopen` FFmpeg / PulseAudio / X11） |
| `piulink-linux-host` | 纯 Rust 被控端守护进程与 Companion/邀请/配对管理 |
| `piulink-stream-host` | 纯 Rust 串流发送引擎 |
| `piulink-direct` | 纯 Rust P2P 跨网直连与打洞隧道工具 |
| `piulink-suite` | 整合端生命周期管理与 `.deb` 打包工具（替代旧版 `piulink-suite-setup` 脚本） |

## 安装

### 方式一：DEB 安装（推荐）

在安装包所在目录运行：

```sh
sudo apt install ./piulink-suite_0.2.0_amd64.deb
```

若系统曾安装旧版 `piulink-client` 或 `piulink-host`，apt 会自动替换为统一的 `piulink-suite`，原有用户目录中的配置与配对凭据保持不变。

安装完成后，可直接从应用菜单打开 **PiuLink**（单一 `.desktop` 入口：`piulink.desktop`）。

### 方式二：用户目录安装（开发/免 root）

将已编译的纯 Rust 二进制放在同一目录 `<bin-dir>` 中，运行：

```sh
piulink-suite install-user --bin-dir <bin-dir>
```

卸载用户目录安装（默认保留 `~/.config/piulink` 配置与配对；加 `--purge-config` 可一并清理）：

```sh
piulink-suite uninstall-user
```

## 初始化与诊断

检查全部组件、systemd 用户服务及 Wayland / X11 / PipeWire / VA-API 运行时就绪状态：

```sh
piulink-suite doctor
piulink-suite status --json
```

启用本机被控端（桌面模式 `desktop`、Niri 模式 `niri` 或无头模式 `headless`），无需联网下载任何运行时：

```sh
piulink-suite setup desktop
systemctl --user enable --now piulink-host.service
```

## 构建与打包

在 Linux 机器上编译全部纯 Rust 二进制并汇集到 `<bin-dir>` 后，可直接用纯 Rust 打包生成单一整合端 DEB：

```sh
cargo build --release --manifest-path apps/linux-suite/rust-suite/Cargo.toml
piulink-suite package-deb --bin-dir <bin-dir> --out dist
```

或在 CI 中调用兼容入口（内部优先委托 `piulink-suite package-deb`）：

```sh
python3 tools/build-linux-deb.py --bin-dir <bin-dir> --packages dist --licenses licenses
```

输出文件为 `dist/piulink-suite_<version>_amd64.deb`（支持 `--arch arm64`）。
