# 快速入门与各平台安装指南

PiuLink 全端采用统一纯 Rust 架构，各桌面与移动端安装入口均已收口为**单包一体化应用**（同时集成控制端与被控能力，不再区分独立客户端与 Host 端）。

## 一、获取安装包

请前往 [PiuLink 官网下载页](https://blog.atipiu.org/piulink/#downloads)（默认通过 CDN 镜像下载并校验 SHA-256），或在 [GitHub Releases](https://github.com/ATIpiu/PiuLink-Community/releases) 下载对应平台安装包：

| 平台 | 安装包形式 | 系统要求与说明 |
| --- | --- | --- |
| **Windows x64** | `PiuLink-Windows-*-win-x64.exe` | 支持 Windows 10 1809（17763）及以上 64 位系统；零 .NET 依赖。仅控制端图形界面依赖 WebView2（缺失时默认在线引导安装，断网/国产/精简系统可改用离线包）；被控服务不依赖 WebView2。 |
| **macOS** | 未签名 `.zip`（Apple Silicon / Intel） | 解压后将 `PiuLink.app` 拖入「应用程序」即可；原生 Cocoa / VideoToolbox / CoreAudio。公开下载包当前未签名、未公证，首次打开如遇拦截请在「系统设置 → 隐私与安全性」允许运行。 |
| **Linux** | `piulink-suite_*_amd64.deb` | 零 .NET / Qt 依赖，支持 Wayland（含 Niri）/ X11 / 无头模式；运行时动态加载系统 `libgtk-3.so.0` 与 `libwebkit2gtk-4.1.so.0`，内置纯 Rust 被控守护进程与 P2P 隧道。 |
| **Android** | 通用版 / ARM64 APK | 包名 `labs.atipiu.piulink`，支持手机、平板、电视；推荐普通设备选通用版，确认 `arm64-v8a` 可选体积更小的 ARM64 专用版。 |
| **iPhone / iPad** | ARM64 未签名 IPA | 支持 iOS / iPadOS 15 及以上；安装到真机前需使用个人证书或签名工具自行签名。 |
| **HarmonyOS（鸿蒙）** | `.hap` 安装包 | 含 ARM64 / x86_64 原生库；真机安装需开启开发者/调试模式并按提示完成签名，或沿用同签名覆盖升级。 |

---

## 二、各平台首次安装与权限

### 1. Windows 一体化整合版
1. 双击运行 `PiuLink-Windows-*-win-x64.exe` 完成安装（默认安装至 `C:\Program Files\ATIPiu Labs\PiuLink Host` 与 `PiuLink Client`；点击「选项」可自定义安装在固定本地磁盘中仅管理员可修改的程序目录）。
2. 安装后从开始菜单或桌面打开 **「PiuLink」**：
   - 左栏选择要连接的设备，右侧进入远端桌面或传输文件。
   - 打开 **「允许连接本机」** 即可开启本机纯 Rust 被控服务（`PiuLinkRustStream`）与邀请接收；在 **「连接设置 → 整合端设置」** 中管理本机服务与自动更新。
3. **远端麦克风驱动（可选）**：如需要将手机/控制端麦克风回传给 Windows 被控端，请安装配套的 PiuLink 虚拟麦克风驱动，并在被控端录音/会议软件中选择对应虚拟输入设备。

#### 国产 / 精简 / 断网 Windows 缺失 WebView2 的解决办法
PiuLink 安装包**不内置** WebView2 离线包；当启动控制端图形界面检测到缺少 WebView2 时，会默认调用微软在线引导程序（`MicrosoftEdgeWebview2Setup.exe`）。在**浪潮等国产系统、精简版、LTSC 或内网断网环境**下，在线下载可能报错 `自动安装 WebView2 运行时失败` 或 `系统仍未检测到 WebView2 运行时`。

请注意：**只有 Windows 控制端图形界面依赖 WebView2，被控端服务（`PiuLinkRustStream` / `PiuLink.Host.exe`）与命令行工具（`piulink.exe` / `piulink-host.exe`）均不依赖 WebView2。** 遇到缺失报错时可按以下任一方式解决：
1. **安装微软独立离线包（推荐）**：从有网设备前往微软官网下载 **WebView2 常青独立安装程序（Evergreen Standalone Installer x64）**，拷贝至目标电脑运行安装后重新打开 PiuLink。
2. **使用固定版本（Fixed Version）免安装**：下载微软 **WebView2 Fixed Version** 压缩包解压至本地目录，设置系统环境变量 `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` 指向该解压目录后再启动 PiuLink。
3. **仅作被控端或改用网页临时控制**：若该电脑仅作为被控端运行，可直接使用被控服务，或由另一台设备通过 Windows 被控端发起的 `/piulink/web` 网页免安装入口进行临时控制。

### 2. macOS
1. 按芯片架构选择对应包（Apple Silicon `osx-arm64` 或 Intel `osx-x64`），解压下载的未签名 `.zip` 后将 `PiuLink.app` 拖入「应用程序」；首次运行如被 Gatekeeper 拦截，请在「系统设置 → 隐私与安全性」中允许打开。
2. 官网当前公开包主打控制端能力（Apple Silicon 真机已验证纯 Rust 控制端与被控端互联；Intel 端以控制端为主）。若在受支持的 Apple Silicon 环境开启被控功能，应用会弹出**置顶拖拽引导窗**协助添加「屏幕录制」与「辅助功能」权限。
3. 请注意：**未签名 ZIP 升级后 macOS 通常不会继承原有 TCC 权限**，更新后如遇黑屏或无法键鼠控制，需在系统设置中重新勾选权限（仅使用固定开发者证书签名的自建包才可保留 TCC 权限）。

### 3. Linux
1. 使用包管理器安装：`sudo apt install ./piulink-suite_*_amd64.deb`。
2. 支持 Wayland（含 Niri）、X11 与无头模式，可与 Windows、macOS、Android、iOS、HarmonyOS 双向局域网及 P2P 串流。

### 4. Android / iOS / HarmonyOS
- **Android**：下载对应 APK 直接安装，按需授予麦克风或局域网发现权限。
- **iPhone / iPad**：使用个人 Apple 开发者证书或常用签名工具对未签名 IPA 签名后安装到 iOS / iPadOS 15+ 设备。
- **HarmonyOS**：在真机开启开发者/调试模式后，使用签名工具完成 `.hap` 签名并安装（后续升级请沿用同一签名覆盖安装）。

---

## 三、升级与卸载清理

- **升级**：直接运行新版整合安装包即可覆盖升级，默认保留现有配置与已配对设备信息。
- **Windows 彻底卸载与清理**：
  1. 在应用内打开 **「帮助与更新 → 卸载与清理」**，工具会调用卸载程序并自动清理 Windows 防火墙入站规则、后台进程、服务与开机启动项。
  2. 卸载默认保留个人配置与配对记录；如需一并清除，可在第二步勾选删除本地设置、保存的电脑列表与更新缓存。
