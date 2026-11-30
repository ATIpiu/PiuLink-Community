# PiuLink macOS 客户端（预览版）

**未在 Mac 真机上验证。** 主播目前预算有限，手头没有 Mac 可供测试。

可连接 Windows 和 Linux Host，支持邀请链接 P2P 打洞。粘贴 Host 的完整邀请会自动选择相应打洞服务；在首页「添加电脑」也可选择「用邀请链接打洞」。支持保存主机、PIN 配对、应用列表、窗口或全屏串流。重新打开时会选中最近连接的主机，恢复它的串流设置和上次使用的应用，可直接开始串流。点「刷新应用」可获取主机当前发布的列表。Linux 客户端与 Mac 共用这个界面。

## 使用

1. macOS 12 或更新版本。选择 `osx-arm64`（Apple Silicon）或 `osx-x64`（Intel）包。
2. macOS 原生构建内置支持设备签名的 PiuLinkStream。仅含界面的交叉构建包需要在「串流引擎」里选择同版本的 PiuLinkStream 可执行文件。
3. 解压，将 PiuLink.app 放到“应用程序”。打开「我的设备」，粘贴 Host 复制的直连邀请链接，或填写局域网 IP、Tailscale 地址。手动指定 Sunshine HTTP 端口时，默认值为 47989。保存后回到「远程控制」选择电脑和应用。
4. 首次 IP 直连时，与电脑主人核对主机首页的标识。核对后可输入连接密码，或请主人点击「仅允许本次」。只有选择信任的设备可以在后续连接时免密。旧版 PIN 主机仍在电脑端输入四位配对码。
5. 「串流设置」可保存所选电脑的画面、音频和输入偏好。配对后可读取 Host 的屏幕列表并为下次连接选屏。Host 和引擎必须支持对应功能。

主机列表保存于 `~/Library/Application Support/PiuLink/hosts.json`。配对凭据由 Moonlight 管理。窗口关闭不会强制终止已运行的串流。配对等待最多 120 秒，应用列表等待最多 20 秒；失败后可重试。保存文件损坏时会禁止覆盖，需修复该文件后重新启动。

## 构建与发布状态

```powershell
pwsh ./apps/macos-client/installers/Build-Mac.ps1 -OutputDirectory ./artifacts/mac-build
```

在 Mac 上打包内置引擎还需要 Xcode、Rust 的两个 macOS 架构目标、Qt 的 qmake 与 macdeployqt。脚本从固定的 Moonlight Qt 版本构建并检查内置引擎的两种架构。启动器需要 .NET 8 SDK 与 PowerShell 7。脚本在 Windows 或 macOS 上交叉发布两个架构，包含 .NET 运行时，打包 `.app` 并保留 ZIP 中的 Unix 执行权限。重复构建应指定新的输出目录。

当前为交叉编译的未签名预览包，尚未在 Mac 上验证窗口、键鼠、配对和视频解码。未完成 Developer ID 签名、公证或正式分发，不能视为即装即用的正式发行版。发布前必须在 Mac 上检查原生库和 apphost 签名，完成签名与公证并跑完整串流验收；不要要求用户关闭系统安全保护。

打包参考：[Avalonia macOS 部署文档](https://docs.avaloniaui.net/docs/deployment/macos)。

## 依赖

- Avalonia 11.3.19（MIT）及其 NuGet 传递依赖，包括 SkiaSharp；准确版本见源码目录 `src/PiuLink.Mac/packages.lock.json`。
- .NET 8 runtime（MIT）随 self-contained 包分发。
- macOS 本机打包的串流引擎基于 Moonlight Qt（GPLv3）。

设备授权原生扩展位于 `packages/client-core/qt-access`。在含递归子模块的 Moonlight Qt v6.2.0 检出上运行 `python3 packages/client-core/qt-access/prepare.py <moonlight-qt 源码目录>`，再依照该版本的 macOS 构建说明编译。签名模块使用设备的 Secure Enclave。两个 macOS 架构的原生编译和实机授权仍待验证。
