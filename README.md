<div align="center">

# PiuLink

**开源、免账号、端到端 P2P 直连的跨平台远程桌面与游戏串流工具**

用手机、平板、电视或另一台电脑，随时随地低延迟控制你的 Windows / macOS / Linux 电脑——远程办公、手柄玩 PC 游戏、互传文件、远程终端，一个软件全搞定。

[官网下载](https://blog.atipiu.org/piulink/#downloads) · [观看 1 分钟短片](https://blog.atipiu.org/piulink/#film) · [GitHub Releases](https://github.com/ATIpiu/PiuLink-Community/releases) · [用户文档](docs/user-guide/) · [交流与反馈](https://blog.atipiu.org/community/)

[![播放 PiuLink 产品短片《让你的电脑，随时回到身边》，时长 1 分 03 秒](sites/downloads/static/media/film-banner.jpg)](https://blog.atipiu.org/piulink/#film)

</div>

---

## PiuLink 能做什么？

- **低延迟远程办公 & PC 游戏串流**：支持硬件编解码、高分辨率与高刷新率（实际表现取决于显示器、显卡硬件与网络），完整支持键鼠、多指触控板与游戏手柄。
- **免注册、不限速、P2P 端到端直连**：局域网自动发现秒连；跨网时在被控电脑开启邀请，扫码或粘贴链接即可 P2P 打洞直连。**不经过服务器中转音视频，不限画质与码率**，也支持搭配自建打洞节点、公网 IP 或 Tailscale 使用。
- **超级屏（隐私虚拟显示器）**：串流时自动切到独立虚拟屏，实体显示器保持熄屏不泄密，断开连接后自动恢复原桌面布局。
- **主被控一体化，装一个包就行**：Windows、macOS、Linux 均提供单包一体化应用，打开即用，既是控制端也是被控端。
- **内置全套远程效率工具**：支持文件与文件夹直传、双向文本剪贴板同步、远端麦克风回传，以及支持断线重连的原生远程终端。
- **安全可控的设备授权**：新设备连接需主机弹窗「允许本次」或输入主机连接密码；「永久信任」仅由被控电脑手动开启，并可随时一键撤销。

---

## 立即下载

官网默认通过高速 CDN 分发并校验 SHA-256，同时提供 GitHub 原始下载与夸克网盘备份。

| 平台 | 官网下载 | GitHub 版本 |
| --- | --- | --- |
| Windows x64 | [一体化整合版 EXE](https://blog.atipiu.org/piulink/?platform=windows#downloads) | [0.8.8](https://github.com/ATIpiu/PiuLink-Community/releases/tag/v0.8.8) |
| macOS | [Apple Silicon / Intel ZIP](https://blog.atipiu.org/piulink/?platform=macos#downloads) | [Apple Silicon 0.8.8](https://github.com/ATIpiu/PiuLink-Community/releases/tag/v0.8.8) · [Intel 0.7.3](https://github.com/ATIpiu/PiuLink-Community/releases/tag/v0.7.3) |
| Linux | [一体化整合版 DEB](https://blog.atipiu.org/piulink/?platform=linux#downloads) | [0.8.8](https://github.com/ATIpiu/PiuLink-Community/releases/tag/v0.8.8) |
| Android | [通用或 ARM64 APK](https://blog.atipiu.org/piulink/?platform=android#downloads) | [0.8.8](https://github.com/ATIpiu/PiuLink-Community/releases/tag/v0.8.8) |
| iPhone / iPad | [ARM64 未签名 IPA](https://blog.atipiu.org/piulink/?platform=ios#downloads) | [0.8.8](https://github.com/ATIpiu/PiuLink-Community/releases/tag/v0.8.8) |
| HarmonyOS（鸿蒙原生） | [未签名 HAP（ARM64 / x86_64）](https://blog.atipiu.org/piulink/?platform=harmony#downloads) | [0.8.8](https://github.com/ATIpiu/PiuLink-Community/releases/tag/v0.8.8) |
| 远程诊断助手 | [Windows / macOS / Linux（官网各平台页）](https://blog.atipiu.org/piulink/#downloads) | [Windows 0.2.2](https://github.com/ATIpiu/PiuLink-Community/releases/tag/assist-0.2.2) · [macOS 0.1.0](https://github.com/ATIpiu/PiuLink-Community/releases/tag/assist-0.1.0) · [Linux 0.1.0](https://github.com/ATIpiu/PiuLink-Community/releases/tag/assist-0.1.0) |

> 提示：P2P 打洞直连在严格对称型 NAT 网络下可能受限；局域网直连、公网地址或自建组网（如 Tailscale）可独立稳定使用。

---

## 30 秒上手

1. **安装 PiuLink**
   - **Windows**：直接运行 `PiuLink-v*-win-x64.exe` 一体化安装包（自动配置系统托盘与被控服务，缺失 WebView2 时自动引导安装）。
   - **macOS**：解压 `.zip` 后将 `PiuLink.app` 拖入「应用程序」，首次打开在「系统设置 → 隐私与安全性」允许运行（当前版本未公证）。
   - **Linux**：安装单包 `PiuLink-v*-linux-amd64.deb`。
   - **Android / iOS / HarmonyOS**：安装对应客户端（iOS / 鸿蒙为未签名包，真机安装前需自签）。
2. **连接你的电脑**
   - **同一局域网**：打开客户端即可自动发现电脑，点击连接并在电脑端确认或输入连接密码。
   - **跨网远程**：在被控电脑「本机被控」中设置连接密码并开启 **P2P 直连邀请**，用另一台设备扫码或粘贴邀请链接即可直连。
3. **开始串流**
   - 点击「桌面」进入远程桌面，或使用工具栏切换分辨率 / 刷新率 / 超级屏、收发文件、开启麦克风回传与远程终端。
   - 如需在 Windows 被控端使用远端麦克风回传，详见 [虚拟麦克风驱动说明](apps/windows-host/audio-driver/README.md)。

---

## 全平台支持一览

| 平台 | 控制端 | 被控端 | 说明 |
| --- | :---: | :---: | --- |
| **Windows x64** | ✅ | ✅ | 一体化整合包：硬件编解码、超级屏虚拟显示器、系统托盘与开机自启、文件互传、麦克风回传、原生 ConPTY 远程终端 |
| **macOS** | ✅ | ✅ | 原生 Cocoa + VideoToolbox / CoreAudio，支持 Apple Silicon 与 Intel，主被控一体 |
| **Linux x64** | ✅ | ✅ | 单包 DEB，内置界面、AV1 / HEVC / H.264 播放器与纯 Rust 被控守护进程 |
| **Android** | ✅ | — | 适配手机、平板与电视：键鼠、触控板（支持速度调节）、手柄、文件互传、麦克风回传与远程终端 |
| **iOS / iPadOS** | ✅ | — | 支持 iOS / iPadOS 15+，ARM64 未签名 IPA，共用统一 Rust 串流与 P2P 隧道引擎 |
| **HarmonyOS** | ✅ | — | 鸿蒙原生预览客户端（ARM64 / x86_64 未签名 HAP） |

---

## 开发者与源码导航

PiuLink 全端采用 **纯 Rust 统一核心架构**，所有平台共用一套串流、隧道与安全授权内核。

| 目录 | 说明 |
| --- | --- |
| [engines/rust/](engines/rust/) | 跨平台纯 Rust 串流 Host / Client 核心与 [P2P 直连隧道](engines/rust/tunnel/README.md) |
| [apps/windows-suite/](apps/windows-suite/README.md) · [apps/windows-client/](apps/windows-client/) · [crates/piulink-host-core/](crates/piulink-host-core/) | Windows 一体化安装器、客户端 UI 与本机被控核心 |
| [apps/macos-client/](apps/macos-client/README.md) · [apps/linux-suite/](apps/linux-suite/README.md) · [apps/ios-client/](apps/ios-client/README.md) · [apps/android/](apps/android/README.md) | 各平台应用壳、原生桥接与打包脚本 |
| [services/rendezvous/](services/rendezvous) | 轻量级 P2P 邀请与打洞信令服务（Go） |

- 本地构建、测试与打包流程：[开发指南](docs/DEVELOPMENT.md) · [贡献说明](CONTRIBUTING.md) · [发布与版本约定](docs/PUBLICATION.md) · [旧主线存档](https://github.com/ATIpiu/PiuLink-Community/tree/history/pre-rust-main-20261127)

---

## 许可协议与代码签名

- **许可协议**：PiuLink 自有独立组件采用 **PolyForm Noncommercial 1.0.0**（允许非商业使用、修改和分享），并附加排除条款：**不允许 Anthropic 公司及其员工，以及 Claude 产品或任何使用 Claude 模型的方式以任何形式使用上述自有独立组件**。GPLv3 组件及其对应源码按 GPLv3 分发，第三方依赖沿用各自许可。详情见 [LICENSE.md](LICENSE.md)。
- **代码签名声明**：Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).
