# PiuLink

PiuLink 让你从手机、平板、电视或另一台电脑连接自己的电脑，远程使用桌面和应用，也可以用手柄玩游戏。分辨率、画面比例和帧率取决于显示器、编解码硬件和网络条件。

[![播放 PiuLink 产品短片《让你的电脑，随时回到身边》，时长 1 分 03 秒](sites/downloads/static/media/film-banner.jpg)](https://blog.atipiu.org/piulink/#film)

[观看短片（1:03）](https://blog.atipiu.org/piulink/#film) · [前往官网下载](https://blog.atipiu.org/piulink/#downloads)

## 全端纯 Rust 统一架构

本仓库 `main` 为**全端统一纯 Rust 主线**：Windows、macOS、Linux、Android 与 iOS 共用统一的 `piulink-stream-host`、`piulink-client-engine`、`piulink-host-core` 与 `piulink-tunnel` 核心，零 .NET / Qt / 历史 C++ 补丁依赖。各平台安装入口已统一收口为**单包一体化应用**（不再区分独立客户端与 Host 端）。

- **统一安全授权机制**：全面停用旧版 4 位 PIN，统一采用 TCP `48011` Marker `0x01` 设备证书 + 主机连接密码 / 邀请密钥授权：
  - 扫码或连接未信任主机时，**Host 端与 Client 端同步弹窗**：Host 端仅提供「允许本次 / 拒绝」（无超时倒计时），Client 端在等待 Host 确认的同时可直接输入主机连接密码（输入正确自动取消 Host 等待弹窗；连续输错 3 次自动退出本次连接；Host 拒绝立即关闭弹窗）。
  - **永久信任**仅允许在 Host 端「安全与已配对设备」列表中手动开启，且**未设置主机连接密码时禁止开启公网 P2P 直连与永久信任**。
- **零配置持久化远程终端（`piulink-terminal-v1`）**：内置原生 ConPTY / PTY 远程终端，支持断线恢复与跨端连接。
- **多打洞服务器并发竞速与局域网超低延迟**：全端 App 设置页支持自定义多打洞服务器列表（并发竞速优先取最快节点），并深度优化 Windows 采编零冗余等待、UDP Pacing、NVENC 单遍编码、Android MediaCodec 低延迟工作频率与 macOS VideoToolbox 会话复用。

[Rust 核心架构](engines/rust/) · [贡献与构建说明](CONTRIBUTING.md) · [旧主线存档](https://github.com/ATIpiu/PiuLink-Community/tree/history/pre-rust-main-20261127)

## 下载与连接

官网默认通过 CDN 镜像下载并校验安装包的 SHA-256，每个文件旁也提供 GitHub 原始下载。

| 平台 | 官网下载 | GitHub 版本 |
| --- | --- | --- |
| Windows x64 | [一体化整合版 EXE](https://blog.atipiu.org/piulink/?platform=windows#downloads) | [0.2.330](https://github.com/ATIpiu/PiuLink-Community/releases/tag/windows-0.2.330) |
| macOS | [Apple Silicon / Intel ZIP](https://blog.atipiu.org/piulink/?platform=macos#downloads) | [0.1.48](https://github.com/ATIpiu/PiuLink-Community/releases/tag/macos-0.1.48) |
| Linux | [一体化整合版 DEB](https://blog.atipiu.org/piulink/?platform=linux#downloads) | [0.2.11](https://github.com/ATIpiu/PiuLink-Community/releases/tag/linux-suite-0.2.11) |
| 远程诊断助手 | [Windows / macOS / Linux（官网各平台页）](https://blog.atipiu.org/piulink/#downloads) | [0.1.0](https://github.com/ATIpiu/PiuLink-Community/releases/tag/assist-0.1.0) |
| Android | [通用或 ARM64 APK](https://blog.atipiu.org/piulink/?platform=android#downloads) | [0.3.411](https://github.com/ATIpiu/PiuLink-Community/releases/tag/android-0.3.411) |
| iPhone / iPad | [ARM64 未签名 IPA](https://blog.atipiu.org/piulink/?platform=ios#downloads) | [0.1.27](https://github.com/ATIpiu/PiuLink-Community/releases/tag/ios-0.1.27) |
| HarmonyOS（鸿蒙原生） | [未签名 HAP（ARM64 / x86_64）](https://blog.atipiu.org/piulink/?platform=harmony#downloads) | [0.1.28](https://github.com/ATIpiu/PiuLink-Community/releases/tag/harmony-0.1.28) |

1. **安装与首次使用**：Windows 直接安装单一整合版 `PiuLink-Windows-*-win-x64.exe`（缺失 WebView2 时自动引导安装，内置系统托盘与开机自启）；macOS 官网当前发布未签名 `.zip`（Apple Silicon / Intel），解压后将 `PiuLink.app` 拖入「应用程序」并在「系统设置 → 隐私与安全性」允许运行（Apple Silicon 本地完整构建也支持打包 `.dmg`）；Linux 安装单包 `piulink-suite_*_amd64.deb`。
2. **连接电脑**：同一局域网下可直接自动发现或手动添加地址；跨网使用时在被控电脑设置连接密码并开启 P2P 邀请，扫码或粘贴链接即可直连（PiuLink 不提供音视频中转，局域网使用无需账号）。
3. **串流与控制**：选择「桌面」或已配置的应用开始串流。Android 客户端可在「设置 → 触控 → 触控板鼠标速度」调节 `0.5×` 至 `4×`，支持桌面快捷栏、文件互传、远端麦克风回传与远程终端。
4. **Windows 远端麦克风**：全新 Windows 电脑如需麦克风回传，请安装配套的 PiuLink 虚拟麦克风驱动并在远端录音应用中选择对应输入。[虚拟麦克风驱动与打包说明](apps/windows-host/audio-driver/README.md)

## 各平台能力

| 平台 | 形态与能力 |
| --- | --- |
| Windows 一体化整合版 | 单一整合安装包（零 .NET 依赖，内置系统托盘与 WebView2 兜底），统一集成控制端与被控服务：桌面/应用捕获、超级屏虚拟显示器与 DP 唤醒恢复、设备授权与配对管理、文件互传、麦克风回传、原生 ConPTY 远程终端。 |
| macOS | 100% 纯 Rust + 原生 Cocoa / VideoToolbox / CoreAudio，支持主被控一体、置顶拖拽录屏/辅助功能引导、单实例防多开、局域网与 P2P 直连（已完成 Apple Silicon 真机互联验证）。应用当前未公证。 |
| Linux 一体化整合版 | 单包 DEB（零 .NET / Qt 依赖），内置 GTK3 + WebKit2GTK Matte Glass 界面、AV1/HEVC/H.264 播放器、纯 Rust 被控守护进程与 P2P 隧道（已完成与 Windows / macOS / Android 双向局域网与 P2P 实机验证）。 |
| Android 手机、平板、电视 | 桌面和游戏串流、键鼠、触控板、手柄、文件互传、麦克风回传、远程终端与熄屏/串流条增强（已完成多设备真机验证）。 |
| iOS / iPadOS | ARM64 未签名 IPA，支持 iOS / iPadOS 15 及以上，共用统一纯 Rust 串流与隧道核心；真机安装前需自行签名。 |
| HarmonyOS（鸿蒙原生） | 公开预览（未签名 HAP，含 `arm64-v8a` / `x86_64`），纯控制端；模拟器已验证，真机安装前需自行签名。 |

> 说明：P2P 打洞直连在严格对称型 NAT 网络下可能失败；局域网直连、已知公网地址或自建组网（如 Tailscale）可独立于邀请服务稳定使用。

## 源码与构建

| 入口 | 内容 |
| --- | --- |
| [Windows 整合版](apps/windows-suite/README.md) · [Windows 控制与被控源码](apps/windows-client/) · [Host 核心](crates/piulink-host-core/) | Windows 一体化安装器、托盘、UI、串流与本机被控核心 |
| [Rust 串流引擎](engines/rust/) · [直连隧道](engines/rust/tunnel/README.md) · [邀请服务](services/rendezvous) | 跨平台串流 Host/Client 核心、P2P 隧道与信令服务 |
| [Android](apps/android/README.md) | 随仓提供的 Android 客户端源码与纯 Rust 原生核心构建入口 |
| [macOS](apps/macos-client/README.md) · [Linux 整合版](apps/linux-suite/README.md) · [iOS](apps/ios-client/README.md) | Apple / Linux 平台打包脚本与构建说明 |

安装 Rust 工具链后，可在仓库根目录使用 `cargo test` 验证各核心 crate；各平台完整打包与发布说明见 [开发指南](docs/DEVELOPMENT.md) 与 [贡献说明](CONTRIBUTING.md)。

## 许可与发布

PiuLink 自有独立组件按 **PolyForm Noncommercial 1.0.0** 授权，可以按许可进行非商业使用、修改和分享。GPLv3 组件及其对应源码按 GPLv3 分发，第三方组件沿用各自许可。[各组件的许可范围](LICENSE.md)

在 [GitHub Releases](https://github.com/ATIpiu/PiuLink-Community/releases) 下载版本附件和 `SHA256SUMS`。源码目录、平台版本及发布约定见 [源码与 Release 说明](docs/PUBLICATION.md)。

## 代码签名声明

Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).
