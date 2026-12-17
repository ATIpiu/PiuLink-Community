# 快速入门与各平台安装指南

PiuLink 全端采用统一纯 Rust 架构，各桌面与移动端安装入口均已收口为**单包一体化应用**（同时集成控制端与被控服务，不再区分独立客户端与 Host 端）。

## 一、获取安装包

请前往 [PiuLink 官网下载页](https://blog.atipiu.org/piulink/#downloads)（默认通过 CDN 镜像下载并校验 SHA-256），或在 [GitHub Releases](https://github.com/ATIpiu/PiuLink-Community/releases) 下载对应平台安装包：

| 平台 | 安装包形式 | 系统要求与说明 |
| --- | --- | --- |
| **Windows x64** | `PiuLink-Windows-*-win-x64.exe` | 支持 Windows 10 1809（17763）及以上 64 位系统；零 .NET 依赖，缺失 WebView2 时自动引导安装，内置系统托盘与开机自启。 |
| **macOS** | `.dmg`（Apple Silicon / Intel） | 拖入「应用程序」即可；原生 Cocoa / VideoToolbox / CoreAudio。应用当前未公证，首次打开如遇拦截请在「系统设置 → 隐私与安全性」允许运行。 |
| **Linux** | `piulink-suite_*_amd64.deb` | 零 .NET / Qt 依赖，内置 GTK3 + WebKit2GTK 界面、AV1/HEVC/H.264 解码、纯 Rust 被控守护进程与 P2P 隧道。 |
| **Android** | 通用版 / ARM64 APK | 包名 `labs.atipiu.piulink`，支持手机、平板、电视；推荐普通设备选通用版，确认 `arm64-v8a` 可选体积更小的 ARM64 专用版。 |
| **iPhone / iPad** | ARM64 未签名 IPA | 支持 iOS / iPadOS 15 及以上；安装到真机前需使用个人证书或签名工具自行签名。 |

---

## 二、各平台首次安装与权限

### 1. Windows 一体化整合版
1. 双击运行 `PiuLink-Windows-*-win-x64.exe` 完成安装（点击「选项」可自定义安装在固定本地磁盘中仅管理员可修改的程序目录）。
2. 安装后从开始菜单或桌面打开 **「PiuLink」**：
   - 左栏选择要连接的设备，右侧进入远端桌面或传输文件。
   - 打开 **「允许连接本机」** 即可开启本机被控服务与邀请接收；在 **「连接设置 → 整合端设置」** 中管理本机服务与自动更新。
3. **远端麦克风驱动（可选）**：如需要将手机/控制端麦克风回传给 Windows 被控端，请安装配套的 PiuLink 虚拟麦克风驱动，并在被控端录音/会议软件中选择对应虚拟输入设备。

### 2. macOS
1. 打开 `.dmg` 并把 `PiuLink.app` 拖入「应用程序」。
2. 首次开启被控功能时，应用会弹出**置顶拖拽引导窗**，按照提示将权限图标直接拖入系统设置的「屏幕录制」与「辅助功能」列表即可（若使用正式签名版本更新，系统会保留原有 TCC 权限，无需重复授权）。

### 3. Linux
1. 使用包管理器安装：`sudo apt install ./piulink-suite_*_amd64.deb`。
2. 支持与 Windows、macOS、Android 双向局域网及 P2P 串流。

---

## 三、升级与卸载清理

- **升级**：直接运行新版整合安装包即可覆盖升级，默认保留现有配置与已配对设备信息。
- **Windows 彻底卸载与清理**：
  1. 在应用内打开 **「帮助与更新 → 卸载与清理」**，工具会调用卸载程序并自动清理 Windows 防火墙入站规则、后台进程、服务与开机启动项。
  2. 卸载默认保留个人配置与配对记录；如需一并清除，可在第二步勾选删除本地设置、保存的电脑列表与更新缓存。
