# PiuLink

PiuLink 让你从手机、平板、电视或另一台电脑连接自己的电脑，远程使用桌面和应用，也可以用手柄玩游戏。分辨率、画面比例和帧率取决于显示器、编解码硬件和网络条件。

[![播放 PiuLink 产品短片《让你的电脑，随时回到身边》，时长 1 分 03 秒](sites/downloads/static/media/film-banner.jpg)](https://blog.atipiu.org/piulink/#film)

[观看短片（1:03）](https://blog.atipiu.org/piulink/#film) · [前往官网下载](https://blog.atipiu.org/piulink/#downloads)

## 全端纯 Rust 主线正式上线（重大更新）

本仓库 `main` 已全面切换为**全端统一纯 Rust 主线**（Windows / macOS / iOS / Android / Linux 共用统一 `piulink-stream-host`、`piulink-client-engine` 与 `piulink-tunnel` 核心，彻底移除旧版 .NET / Qt / 历史 C++ 补丁线）。Linux 同步收敛为**唯一纯 Rust 整合端 `0.2.0`**（仅 4.42 MiB，较旧版 65.17 MiB 瘦身 93%），连接授权协议与 Windows / Android 全面对齐（停用 4 位 PIN，统一采用 TCP 48011 Marker `0x01` 设备证书 + 访问密码 / 邀请密钥授权，支持局域网与 P2P 打洞直连）。各端构建入口见[贡献说明](CONTRIBUTING.md)。

[Rust 串流核心](engines/rust/) · [旧主线存档](https://github.com/ATIpiu/PiuLink-Community/tree/history/pre-rust-main-20261127)

## 下载与连接

官网默认通过 CDN 镜像下载并校验安装包的 SHA-256。每个文件旁也提供 GitHub 原始下载。

| 平台 | 官网下载 | GitHub 版本 |
| --- | --- | --- |
| Windows x64 | [整合版 EXE](https://blog.atipiu.org/piulink/?platform=windows#downloads) | [0.2.306](https://github.com/ATIpiu/PiuLink-Community/releases/tag/windows-0.2.306) |
| Android | [通用或 ARM64 APK](https://blog.atipiu.org/piulink/?platform=android#downloads) | [0.3.391](https://github.com/ATIpiu/PiuLink-Community/releases/tag/android-0.3.391) |
| iPhone / iPad | [ARM64 未签名 IPA](https://blog.atipiu.org/piulink/?platform=ios#downloads) | [0.1.20](https://github.com/ATIpiu/PiuLink-Community/releases/tag/ios-0.1.20) |
| 鸿蒙 | [ARM64 / x86_64 未签名 HAP](https://blog.atipiu.org/piulink/?platform=harmony#downloads) | [0.1.22](https://github.com/ATIpiu/PiuLink-Community/releases/tag/harmony-0.1.22) |
| macOS | [Apple Silicon 或 Intel ZIP](https://blog.atipiu.org/piulink/?platform=macos#downloads) | [0.1.35](https://github.com/ATIpiu/PiuLink-Community/releases/tag/macos-0.1.35) |
| Linux | [整合版 DEB](https://blog.atipiu.org/piulink/?platform=linux#downloads) | [0.2.0](https://github.com/ATIpiu/PiuLink-Community/releases/tag/linux-suite-0.2.0) |

**2026-12-14 里程碑更新**：全端纯 Rust 主线正式取代旧 `main` 分支，全平台深度瘦身版与**零配置持久化远程终端（`piulink-terminal-v1`）**同步上线——**Windows 整合版 `0.2.307`**（`18.25 MiB`，较旧版 83.68 MiB 瘦身 78%，零 .NET 依赖，后台常驻仅 ~12 MB，彻底移除独立宿主窗口与快捷方式并原生内置 ConPTY 远程终端）、**macOS `0.1.36`**（Apple Silicon ZIP `7.15 MiB` / DMG `5.54 MiB`，较旧版 71.66 MiB 瘦身 90%，彻底移除 Qt6/SDL2/FFmpeg 换装原生 VideoToolbox 播放器）、**Android `0.3.392`**（ARM64 `8.70 MiB` / 通用版 `25.34 MiB`，支持免配置持久化远程终端与熄屏/串流条增强）、**Linux 唯一整合版 `0.2.0`**（`piulink-suite_0.2.0_amd64.deb`，`4.42 MiB`，零 .NET / Qt 依赖），并完成 Windows / Linux / macOS / Android 四端真机互联验证。iOS `0.1.20` 同步运行在统一纯 Rust 核心上。

1. Windows 安装整合版后打开 PiuLink。要连接别人，在首页输入邀请链接或电脑地址。要让别人连接自己，在首页分享邀请，再核对连接请求中的设备标识。Android 手机、平板和电视可选通用版。
2. 第一次连接建议让两台设备使用同一局域网。在客户端发现或手动添加电脑，按提示在 Host 确认配对。
3. 选择「桌面」或已配置的游戏、应用开始串流。Windows Host 与各客户端均可直接启动，局域网使用无需 PiuLink 账号。
4. 异地使用可手动添加可达地址、使用自己配置的 Tailscale，或在支持的版本上使用 Host 生成的私有邀请。邀请服务用于发现地址和协商直连，目前属实验功能。PiuLink 不提供音视频中转。

在 Android 客户端的「设置 → 触控 → 触控板鼠标速度」可选 0.5× 至 4×。串流中也可从菜单直接调速，选择后立即生效。此设置作用于触控板模式下的单指移动与拖动。

全新 Windows 电脑安装 Host 后，麦克风回传还需要适用的 PiuLink 虚拟麦克风驱动。已有 PiuLink 录音设备的电脑可以在 Android 串流菜单点「开启远端麦克风」、授予录音权限，并在远端会议或录音应用中选择相应的输入。[虚拟麦克风驱动与打包说明](apps/windows-host/audio-driver/README.md)

## 各平台能做什么

| 平台 | 用途与进展 |
| --- | --- |
| Windows Host | 捕获桌面和应用、配对客户端、选择实体或虚拟屏、恢复显示布局。支持配对设备传文件和兼容录音设备上的麦克风回传。 |
| Windows Client | 管理主机、启动桌面与游戏、设置串流画质，提供图形界面和命令行。 |
| Android 手机、平板、电视 | 桌面和游戏串流、键鼠、触控、手柄。手机和平板另有桌面快捷栏、文件互传、麦克风回传和 SSH 终端。 |
| Linux 整合版 | 0.2.0 全面纯 Rust 化（唯一整合端 DEB，仅 4.42 MiB），零 .NET / Qt 依赖。单包内置原生 GTK3 + WebKit2GTK Matte Glass 控制端、AV1/HEVC/H.264 播放器、纯 Rust 被控端与 P2P 隧道，已完成与 Windows 整合端双向局域网与 P2P 实机验证。 |
| macOS | 0.1.35 全面 100% 纯 Rust 化（Apple Silicon ZIP 7.15 MiB / DMG 5.54 MiB，Intel ZIP 8.84 MiB / DMG 7.22 MiB），内置原生 VideoToolbox/CoreAudio/Cocoa 播放器与直连工具，零 Qt/SDL2/FFmpeg 依赖。应用未签名、未公证。 |
| iOS / iPadOS | 0.1.20 提供 ARM64 未签名 IPA，支持 iOS / iPadOS 15 及以上。iPhone 模拟器完成桌面影音和输入验证；真机安装前需自行签名。 |
| HarmonyOS NEXT | 原生客户端 0.1.22 提供 ARM64 / x86_64 未签名 HAP。API 24 模拟器已安装并发现局域网主机。 |

主播目前预算有限，手头没有用于实测的苹果设备。

Windows 主链路和 Android 已有真机串流验证。直连邀请在部分家庭网络上仍会超时；使用已知地址或局域网发现可以独立于邀请服务连接。当前集成引擎标记为开发版本。

## 源码与构建

| 入口 | 内容 |
| --- | --- |
| [Windows 整合版](apps/windows-suite/README.md) · [Windows Host](apps/windows-host/README.md) · [串流引擎](engines/rust/host/README.md) | 主机源码、引擎固定版本及补丁、安装器和验证脚本 |
| [Windows Client](apps/windows-client/README.md) · [命令行](docs/CLI.md) | Windows 控制端、原生播放器、配对与串流命令 |
| [Android](apps/android/README.md) | 随仓库提供的 Android 源码、原生依赖和签名构建入口 |
| [Linux Host](apps/linux-host/README.md) · [Linux Client](apps/linux-client/README.md) · [macOS](apps/macos-client/README.md) · [iPhone](apps/ios-client/README.md) | 平台要求、实现及打包入口 |
| [共享客户端库](packages/client-core/README.md) · [直连传输](engines/rust/tunnel/README.md) · [邀请服务](services/rendezvous) | 主机记录、连接协议、客户端与服务端实现 |

在 Windows 安装 .NET 8 SDK、PowerShell 7 和 Rust 工具链后，从仓库根目录执行：

```powershell
pwsh ./tools/Check-Project.ps1
pwsh ./tools/Check-Project.ps1 -Build -Tests
```

第一条检查项目引用和文档链接，第二条编译并运行现有 .NET 测试。Android 和原生核心、enet 源码已一同收录。详见[开发指南](docs/DEVELOPMENT.md)。

## 许可与发布

PiuLink 自有独立组件按 **PolyForm Noncommercial 1.0.0** 授权，可以按许可进行非商业使用、修改和分享。GPLv3 组件及其对应源码按 GPLv3 分发，第三方组件沿用各自许可。[各组件的许可范围](LICENSE.md)

在 [GitHub Releases](https://github.com/ATIpiu/PiuLink-Community/releases) 下载版本附件和 `SHA256SUMS`。源码目录、平台版本及发布约定见[源码与 Release 说明](docs/PUBLICATION.md)。

## 代码签名声明

Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).
