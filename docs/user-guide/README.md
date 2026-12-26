# PiuLink 官方用户文档与知识库

欢迎使用 **PiuLink**——跨平台远程桌面与游戏串流工具。你可以从手机、平板、电视或另一台电脑连接自己的电脑，远程使用桌面与应用，也可以用手柄、键鼠或触控板玩游戏；Windows 被控端还支持生成一次性网页链接（`/piulink/web`），供临时免安装控制或远程演示使用。

> **官网下载**：[https://blog.atipiu.org/piulink/](https://blog.atipiu.org/piulink/) · **GitHub 发布页**：[ATIpiu/PiuLink-Community Releases](https://github.com/ATIpiu/PiuLink-Community/releases)  
> **文档核验基线**：基于 PiuLink 主仓库最新全端纯 Rust 源码（`v0.7.11`；其中 Windows / macOS / Linux / Android 公开包为 `0.7.11`，iOS 为 `0.7.1`，HarmonyOS 为 `0.7.2`）全端审阅校准。

---

## 各端最新版本与角色总览

| 平台 | 最新版本 | 角色定位 | 架构概况 | 状态标签 |
| --- | --- | --- | --- | --- |
| **Windows** (x64) | `0.7.11` | 控制端 + 被控端（单包一体化） | 纯 Rust（Matte UI 基于 Dioxus Desktop / Edge WebView2） | ✅ 正式支持（零 .NET 依赖） |
| **macOS** (Apple Silicon / Intel) | `0.7.11` | 控制端 + 被控端（单包一体化） | 纯 Rust（`piulink-mac` + `PiuLinkStream` + `PiuLinkHost`，原生 Cocoa / WKWebView / VideoToolbox / CoreAudio） | ✅ 公开包可用（未签名 ZIP，零 .NET/Qt 依赖） |
| **Linux** (`amd64`，支持打包 `arm64`) | `0.7.11` | 控制端 + 被控端（`piulink-suite` 整合端） | 纯 Rust（GTK3 + WebKit2GTK 动态加载，Player 需 X11/XWayland） | ✅ 正式支持（DEB / 免 root 用户安装） |
| **Android**（含平板 / Android TV） | `0.7.11` | 控制端 + 🧪 实验性手机被控端（Phone Host） | 轻壳 UI + 全量纯 Rust 核心（`android-core` + `piulink-android-host`，AAudio 无锁 SPSC + NDK `AMediaCodec`） | ✅ 控制端正式支持 / 🧪 手机被控端实验性支持 |
| **iOS / iPadOS** (ARM64) | `0.7.1`（源码 `0.7.11`） | **仅控制端** | Moonlight iOS 定制 + `PiuLinkCore.xcframework` | 🧪 公开预览（未签名 IPA，真机待验收） |
| **HarmonyOS**（鸿蒙原生） | `0.7.2`（源码 `0.7.11`） | **仅控制端** | Moonlight Harmony 定制 + Rust 原生库 | 🧪 公开预览（未签名 HAP，模拟器已验，真机待验收） |

> 状态标签说明：`✅ 正式支持` 已在主线可用并完成验证 · `🧪 公开预览` 已提供预览包但部分能力或真机验收仍在进行 · `⚠️ 部分支持` 仅限特定环境或子功能 · `🚧 占位/未实装` 界面已预留但尚未打通后端 · `❌ 暂不支持` 当前版本无此能力。

---

## 文档导航

1. **[快速入门与安装指南](quickstart.md)**
   - 六端最新安装包说明、系统要求、首次权限设置（含 macOS TCC 权限与 Linux X11/XWayland 依赖）、Windows WebView2 离线方案，以及各端升级与彻底卸载。
2. **[连接、配对与安全授权](connection-and-security.md)**
   - 局域网 mDNS 发现、公网 P2P 邀请直连、多打洞服务器并发竞速与时钟锚定、网页免安装临时控制/远程演示（`/piulink/web`）边界、设备证书与访问密码授权模型，以及全端口速查表。
3. **[串流控制与各端设置全表](streaming-and-features.md)**
   - 全端功能能力矩阵、Windows / macOS / Linux / Android / iOS / HarmonyOS **每个真实设置项、默认值与可选项**、完整快捷键与悬浮菜单、超级屏/虚拟屏、麦克风回传、文件互传、持久化远程终端与锁屏自动解锁。
4. **[故障排查与自助诊断](troubleshooting.md)**
   - 高频错误排查（服务未启动、首帧超时、TLS 证书不符、`os error 997`、第三方安全软件/防火墙拦截、独立 Sunshine 共存）、20 位诊断回执双端联合排查，以及按真实源码校准的各端 CLI 自检命令。
5. **[常见问题解答（FAQ）](FAQ.md)**
   - 端口修改、网页端边界、WebView2 离线处理、账号隐私、P2P 穿透、Linux/macOS/移动端常见差异与开源许可说明。
