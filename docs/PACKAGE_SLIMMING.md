# 安装包瘦身标准与发布流程

本说明固化全平台安装包体积控制基线、内置构建瘦身步骤以及本地发布到 GitHub 与官网 VPS 的标准流程。

## 当前体积基线与瘦身目标

| 平台包 | 旧 .NET/Qt 瘦身基线 (`2026-12-05`) | 当前全端纯 Rust 线实测 (`updates/channels.json`) | 体积主要来源 |
| --- | --- | --- | --- |
| Windows 整合版 (`win-suite`) | 82.08 MiB (`0.2.266`) | **18.37 MiB** (`0.2.310`) | 纯 Rust 单包整合 EXE（零 .NET 运行时与 Qt 依赖） |
| macOS Apple Silicon (`mac-arm64`) | 71.75 MiB (`0.1.23`) | **7.32 MiB** (`0.1.39`) | 纯 Rust + 原生 Cocoa / VideoToolbox / CoreAudio |
| macOS Intel (`mac-x64`) | 78.46 MiB (`0.1.23`) | **8.84 MiB** (`0.1.36`) | 纯 Rust + 原生 Cocoa / VideoToolbox / CoreAudio |
| Linux 整合版 DEB (`linux-suite`) | 30.81 MiB (`0.1.23` 旧客户端) | **3.04 MiB** (`0.2.1`) | 纯 Rust 单包 DEB（GTK3 + WebKit2GTK，零 .NET / Qt） |
| Android 通用版 (`android-client`) | 22.79 MiB (`0.3.374`) | **25.37 MiB** (`0.3.393`) | 4 ABI 原生库 + R8 压缩 |
| Android ARM64 (`android-arm64`) | 7.94 MiB (`0.3.374`) | **8.73 MiB** (`0.3.393`) | 单 ABI 原生库 + R8 压缩 |
| iOS (`ios-client`) | 5.81 MiB (`0.1.15`) | **6.24 MiB** (`0.1.20`) | Xcode Release + 单架构 ARM64（`strip -S` + `zip -9`） |

## 已固化的构建期瘦身标准

1. **Windows（[VendorCodecs.targets](../apps/windows-host/src/PiuLink.Host/VendorCodecs.targets) / [PiuLink.Host.Setup.wixproj](../apps/windows-host/installers/PiuLink.Host.Setup/PiuLink.Host.Setup.wixproj) / [ShareTarget 启动器](../apps/windows-host/src/PiuLink.ShareTarget/launcher/CMakeLists.txt)）**
   - 从用户 MSI 载荷排除 `*-source.tar.*`（剔除 `corresponding-source.tar.xz` 16.77 MiB 与 `primary-source.tar.xz` 2.45 MiB；对应源码按 GPLv3 第 6(d) 条随 GitHub Release / 公开仓库同级提供），由 [Test-HostInstaller.ps1](../apps/windows-host/installers/Test-HostInstaller.ps1) 断言拦截回归。
   - 通过 `ShareTarget\PiuLink.ShareTarget.exe` 原生 HostFXR 启动器复用 `INSTALLFOLDER` 的单份 .NET 8 运行时，消除与 Host 重复的 274 个运行时/WinSDK 文件（168.55 MiB），保留 `ATIPiuLabs.PiuLink.Share` MSIX 稀疏包清单，并由 [Test-HostInstaller.ps1](../apps/windows-host/installers/Test-HostInstaller.ps1) 校验 `coreclr.dll` 仅保留 1 份。
   - 统一在 `PiuLink.Host`、`PiuLink.Host.Cli` 与 `PiuLink.ShareTarget` 启用 `<SatelliteResourceLanguages>en;zh-Hans;zh-Hant</SatelliteResourceLanguages>`，裁掉多余卫星语言目录。
   - Rust `engines/rust/host`、`engines/rust/web-session`、`engines/rust/tunnel` 与 `apps/windows-client/rust-client` 启用 `[profile.release]`（`opt-level = "s"`、`lto = "thin"`、`codegen-units = 1`、`strip = "symbols"`），`piulink-web-host.exe` 由 12.93 MiB 降至 7.20 MiB，`piulink-direct.exe` 由 7.62 MiB 降至 5.11 MiB，Client MSI 由 9.64 MiB 降至 7.27 MiB。
   - 实测 `0.2.266` 线上发布体积从 `110.02 MiB` 降至 **82.08 MiB**（Host MSI `100.14 → 74.50 MiB`；Client MSI `9.64 → 7.27 MiB`；未压缩安装体积 `444.74 → 231.72 MiB`，`601 → 327` 个文件）；`ShareTargetLauncher.rc` 内嵌 `VS_VERSION_INFO 2.0.0.0` 确保从 `0.2.264` 升级覆盖完整保留 `PiuLink.ShareTarget.exe`。剩余离线体积构成为 `.NET 8 + WinSDK` 173.30 MiB、编解码器 33.46 MiB、Rust 原生二进制 17.58 MiB 与 ViGEmBus 6.00 MiB；后续若需继续下探，仅需按需下载软编（`libx265.dll` 16.20 MiB + `SvtAv1Enc.dll` 5.48 MiB）或切换 Host 为 Framework-Dependent 运行时。

2. **macOS（[build-bundle.py](../apps/macos-client/installers/build-bundle.py) / [PiuLink.Mac.csproj](../apps/macos-client/src/PiuLink.Mac/PiuLink.Mac.csproj) / `engines/rust/integration/macos-host/Cargo.toml`）**
   - `prune_qt_bloat` 剔除内嵌 `PiuLinkStream.app` 内的 `Headers` 目录/符号链接、`*.dSYM`、`*.prl`、`*.a` 与 `*.debug`；随后执行 `thin_and_strip_macho` 对 `PiuLinkStream.app` 与 `Contents/Resources/managed` 内的通用动态库/运行时（Avalonia/SkiaSharp/HarfBuzzSharp/CoreCLR）按目标架构剔除冗余切片、剥离调试符号并逐个重签后再整体深签校验。
   - `.csproj` 通过 `<SatelliteResourceLanguages>en;zh-Hans;zh-Hant</SatelliteResourceLanguages>` 裁掉无用卫星资源目录（macOS 与 Linux 构建同时生效），`engines/rust/integration/macos-host/Cargo.toml` 启用 `[profile.release]`（`opt-level = "s"`、`lto = "thin"`、`codegen-units = 1`、`strip = "symbols"`）。
   - [.github/workflows/macos-preview.yml](../.github/workflows/macos-preview.yml) 校验单架构产物切片、签名完整性与环回功能；`0.1.23` 实测分别降至 **71.75 MiB** (`arm64`) 与 **78.46 MiB** (`x64`)。

3. **Rust 共享核心与跨平台原生程序（`engines/rust/integration/portable/Cargo.toml`、`engines/rust/host/Cargo.toml`、`engines/rust/web-session/Cargo.toml`、`engines/rust/tunnel/Cargo.toml`、`apps/windows-client/rust-client/Cargo.toml`、`engines/rust/integration/android-core/Cargo.toml`）**
   - 统一开启 `opt-level = "s"`、`lto = "thin"`、`codegen-units = 1`、`strip`（`portable` 与 `android-core` 使用 `strip = "debuginfo"` 保留 C ABI 与 JNI 导出符号；独立可执行端使用 `strip = "symbols"`）。

4. **Linux（[Linux 整合版说明](../apps/linux-suite/README.md) / [build-linux-deb.py](../tools/build-linux-deb.py)）**
   - 纯 Rust 整合版单包 DEB（`piulink-suite_*_amd64.deb`）启用 `opt-level = "s"` / `lto = "thin"` / `strip` 与 `dpkg-deb -z9` 压缩，零 .NET / Qt 运行时依赖，`0.2.1` 实测降至 **3.04 MiB**。

5. **HarmonyOS（历史归档）**
   - HarmonyOS 客户端源码已从当前纯 Rust 主线移出；历史构建基线（`0.1.19` 31.57 MiB）可在历史分支查阅。

6. **Android（[build.gradle](../piulink-android/app/build.gradle) / [android-core Cargo.toml](../engines/rust/integration/android-core/Cargo.toml)）**
   - 默认提供仅含 `arm64-v8a` 的精简 APK 并保持 `minifyEnabled true`、`shrinkResources true`；`android-core` 开启 `opt-level = "s"`、`lto = "thin"`、`codegen-units = 1`、`strip = "debuginfo"`，`0.3.374` 实测分别降至 **7.94 MiB** (`arm64-v8a`) 与 **22.79 MiB** (`universal`)。

7. **iOS（[.github/workflows/ios-preview.yml](../.github/workflows/ios-preview.yml)）**
   - 打包 IPA 前执行 `xcrun strip -S` 剥离调试符号（保留全局 Rust 核心连接符号供 `verify-rust-link.sh` 校验）并使用 `zip -9qry` 高压压缩，`0.1.15` 实测降至 **5.81 MiB**。

8. **体积极限校验脚本**
   - 运行 `pwsh ./tools/Check-PackageSizes.ps1`（可选 `-StageDirectory <目录>`）检查当前安装包相对软目标与硬上限的状态；超出硬上限直接报错失败。

## 自有机器标准发布与官网同步流程

1. Windows / Android 本地直接执行 [Publish-Release.ps1](../tools/Publish-Release.ps1)，由本机完成签名、打包、GitHub Release 创建及可选的本地安装。
2. 其余由 CI 产出的平台产物通过本机执行发布与归档，不在 GitHub Actions 上跑整包中转上传或本地全量复下载做多余重复校验。
3. **每次发布必做——同步官网与 GitHub `README.md`**：在任意平台 Release 索引进 `updates/channels.json` 后，按需补充 [Experience.jsx](../sites/downloads/src/Experience.jsx) 与 [README.md](../README.md) 的更新摘要，然后执行 `pwsh ./tools/Publish-PublicSurfaces.ps1`（内部自动运行 [sync-public-surfaces.py](../tools/sync-public-surfaces.py) 同步 [catalog.js](../sites/downloads/src/catalog.js)、[device.js](../sites/downloads/src/device.js)、[release-integrity.json](../sites/downloads/src/release-integrity.json) 和 [README.md](../README.md)，构建站点并校验 SEO，先增量原子部署至 `atipiu-vps` `https://blog.atipiu.org/piulink/`，再推送 `main` 触发 [website.yml](../.github/workflows/website.yml) 同步 GitHub Pages 并通过 `check-live-seo.mjs` 校验双端站点）。
