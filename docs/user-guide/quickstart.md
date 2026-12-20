# 快速入门与安装指南

> **角色说明**：**Windows / macOS / Linux 桌面端**为单包一体化应用（同时集成控制端与被控端能力）；**Android / iOS / HarmonyOS 移动端均为纯控制端**，不支持作为被控端（Host）被其他设备连接。

## 一、各端最新安装包与系统要求

| 平台 | 最新版本 | 官方发布包形态 | 最低系统要求 | 状态 |
| --- | --- | --- | --- | --- |
| **Windows** | `0.2.329` | `PiuLink-Windows-0.2.329-win-x64.exe`（WiX v6 Burn 统一整合包，内部串联 Host MSI + Client MSI，零 .NET 依赖） | 64 位 **Windows 10 1809（17763）+** | ✅ 正式支持 |
| **macOS** | `0.1.48` | `PiuLink-Mac-0.1.48-osx-arm64-unsigned.zip`（Apple Silicon）/ `osx-x64-unsigned.zip`（Intel） | 控制端 **macOS 12.0+**；被控端 **macOS 13.0+**；5.1/7.1 环绕声 **14.2+**；HEVC Main10 HDR **15.0+（仅 Apple Silicon）** | ✅ 可用（未签名 ZIP） |
| **Linux** | `0.2.10` | `piulink-suite_<版本>_amd64.deb`（打包器亦支持 `arm64`，自动平滑替换旧版 `piulink-client`/`piulink-host`）；也支持免 root 用户目录安装 | `libc6 >= 2.31`；图形界面需 `GTK3` + `WebKit2GTK 4.1`；**播放器当前需 X11/XWayland** | ✅ 正式支持（无新版 AppImage/RPM） |
| **Android** | `0.3.410` | `PiuLink-Android-0.3.410-nonRoot-universal-release.apk`（通用推荐）/ `...-arm64-v8a-release.apk`（ARM64 精简版） | **Android 8.0（API 26）+**（支持手机 / 平板 / Android TV） | ✅ 正式支持 |
| **iOS / iPadOS** | `0.1.27` | `PiuLink-iOS-0.1.27-arm64-unsigned.ipa`（需自行签名安装） | **iOS / iPadOS 15.0+**（仅 ARM64） | 🧪 公开预览（真机待验收） |
| **HarmonyOS** | `0.1.28` | `PiuLink-HarmonyOS-0.1.28-unsigned.hap`（含 `arm64-v8a` + `x86_64`，真机需自行签名） | API 26 编译（已在 HarmonyOS 6.0.1 / 6.1.1 模拟器验证） | 🧪 公开预览（真机待验收） |

> 提示：官方公开渠道的 **Windows** 整合包支持应用内差分增量更新；**iOS / HarmonyOS** 若要真机安装请使用自签工具（App Store 分发构建会自动隐藏应用内更新入口）。

---

## 二、各端首次安装与权限设置

### 1. Windows（`0.2.329`）
- **安装**：运行 `PiuLink-Windows-0.2.329-win-x64.exe` 按向导完成。整合包已默认使用独立服务名 **`PiuLinkRustStream`** 与基础端口 **`48989`**，**默认与本机独立 Sunshine 共存**（避开 `47989`）。
- **WebView2 运行时要求**：
  - 控制端图形界面（`PiuLink.Client.Rust.exe`，Dioxus Desktop Matte UI）**仍依赖 Microsoft Edge WebView2 Runtime**；被控端守护进程/服务（`PiuLink.Host.exe` / `PiuLinkRustStream`）及两端 CLI **不依赖** WebView2。
  - 首次启动若缺失 WebView2，客户端会弹窗提示自动下载安装（静默参数 `/silent /install`）。
  - **离线或下载失败时**：请手动前往微软官方下载 Evergreen WebView2 Runtime 离线安装器（`MicrosoftEdgeWebview2Setup.exe` 或 Standalone Installer）完成安装后再启动。
- **开启被控**：打开应用首页右侧 **「接收连接」** 卡片，开启 **「开启邀请」**；如需管理本机服务、编码、虚拟屏或高级网络，点击底栏 **「本机被控中心」**（或点击顶部设置后切换到 **「本机被控中心」**）。
- **检查更新**：前往 **「客户端偏好 → 版本与更新」**（或「本机被控中心 → 概览与安全」右下卡片）。

### 2. macOS（`0.1.48`）
- 解压 `.zip` 后将 `PiuLink.app` 拖入 **`/Applications`**。首次打开未签名包如被 Gatekeeper 拦截，请在「系统设置 → 隐私与安全性」点击「仍要打开」。
- **需按功能授予的系统权限**：
  1. **录屏与系统录音（Screen Recording）**：被控端采集桌面必需（应用内置置顶拖拽引导窗）。**注意**：未签名 ZIP 升级后 TCC 权限不会继承，升级后需重新授权。
  2. **辅助功能（Accessibility）**：被控端响应远程键鼠与输入焦点查询必需。
  3. **本地网络（Local Network / Bonjour `_nvstream._tcp`）**：局域网自动发现与连接必需。
  4. **系统音频录制**：macOS 14.2+ Core Audio 5.1/7.1 环绕声采集必需。
  5. **麦克风**：控制端向远端回传本机麦克风时必需。
  6. **「下载」文件夹**：接收文件保存至 `~/Downloads/PiuLink` 时首次触发。
- **特殊说明**：虚拟 HID 手柄需要 Apple 签发的 `com.apple.developer.hid.virtual.device` 权限，默认未签名预览包不包含；虚拟屏幕助手仅在 `--preview-virtual-displays` 构建中提供。

### 3. Linux（`0.2.10`）
- **方式 A：DEB 安装（推荐）**
  ```bash
  sudo apt install ./piulink-suite_0.2.10_amd64.deb
  ```
- **方式 B：免 root 用户目录安装**
  ```bash
  piulink-suite install-user --bin-dir ~/.local/bin
  ```
  会安装到 `~/.local/bin`、`~/.local/share/applications/piulink.desktop` 与 `~/.config/systemd/user/piulink-host.service`。
- **初始化并启动被控端服务**：
  ```bash
  piulink-suite setup desktop   # 可选：desktop | niri | headless
  systemctl --user enable --now piulink-host.service
  ```
- **运行时依赖与环境边界**：
  - 核心库按需 `dlopen` 动态加载（无需 `-dev` 包）：`libgtk-3.so.0`、`libwebkit2gtk-4.1.so.0`、`libavcodec`、`libpipewire-0.3.so.0` / `libpulse-simple.so.0` + `pulseaudio-utils`（音频与虚拟麦克风）、`libX11.so.6` + `libXtst.so.6`（窗口与输入）、`libva.so.2` + `/dev/dri/renderD128`（VA-API 硬解）。
  - **重要边界**：`piulink-linux-player` 目前仍需 **X11 / XWayland** 渲染，纯 Wayland 且无 XWayland 环境下控制端无法播放。
  - **输入权限**：Host 键鼠默认走 `XTest`，若 `/dev/uinput` 可写则自动启用 `xtest+uinput`。
  - **剪贴板**：依赖外部工具 `wl-clipboard`（Wayland）或 `xclip` / `xsel`（X11）。

### 4. Android / Android TV（`0.3.410`）
- 下载并安装 APK（普通手机/平板/电视优先选 `universal` 通用版，已知纯 ARM64 设备可选 `arm64-v8a` 精简版）。
- 支持 Android TV（内置 Leanback 启动器与电视横幅）、平板双栏布局、自由窗口与后台画中画（PiP）。
- 首次使用时按提示授予「本地网络 / 附近设备」权限；如需向远端回传语音或接收文件通知，按提示授予「麦克风」与「通知」权限。

### 5. iOS / iPadOS（`0.1.27` 预览）与 HarmonyOS（`0.1.28` 预览）
- 官方发布的均为未签名预览包（`.ipa` / `.hap`），请通过个人开发者证书或签名工具安装。
- 首次连接局域网主机时请允许「本地网络」访问；回传语音时请允许「麦克风」权限。

---

## 三、升级与彻底卸载

- **Windows**：
  - 升级：在 **「客户端偏好 → 版本与更新」** 检查并执行应用内增量更新，或直接运行新版整合 `.exe`（升级不会删除任何配对证书与设置）。
  - 卸载：打开 Windows **「设置 → 应用 → 已安装的应用」** 卸载 PiuLink，或重新运行整合安装包选择 **「卸载」**。默认自动清理临时恢复/日志/历史/更新缓存目录（`DisplayRecovery`、`RustAudioRecovery`、`TerminalHistory`、`RustHost\*.log`、`Updates`、`Installers`、`send-queue`），保留配对证书与个人设置以便重装沿用。
  - 彻底清除数据：运行 `PiuLink-Cleanup.ps1 -Uninstall -ClearUserData`（或在 MSI 卸载命令传入 `PIULINK_REMOVE_USER_DATA=1`），会一并清理 `%LOCALAPPDATA%\PiuLink\RustHost`、`default-stream-settings.json` 及空父目录。
- **macOS**：
  - 如曾开启登录启动，请先在应用内或「系统设置 → 登录项」取消注册；再将 `/Applications/PiuLink.app` 移到废纸篓。
  - 如需彻底清理数据，删除 `~/Library/Application Support/PiuLink/`（配置与配对）、`~/Library/Caches/PiuLink/`（缓存）、`~/Library/Logs/PiuLink/`（日志）与 `~/Downloads/PiuLink/`（收到的文件，按需保留）。
- **Linux**：
  - DEB 卸载：`sudo apt remove piulink-suite`（如需连配置清理使用 `purge`）。
  - 免 root 卸载：`piulink-suite uninstall-user`（默认清理 `~/.cache/piulink*` 缓存并保留 `~/.config/piulink` 与 `~/.local/share/piulink-linux`；加 `--purge-config` 同时清除配置、状态与数据目录）。
- **Android / iOS / HarmonyOS**：直接在系统桌面卸载对应 App 即可。
