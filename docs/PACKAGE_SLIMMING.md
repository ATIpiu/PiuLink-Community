# 安装包瘦身标准与发布流程

本说明固化全平台安装包体积控制基线、内置构建瘦身步骤以及本地发布到 GitHub 与官网 VPS 的标准流程。

## 当前体积基线与瘦身目标

| 平台包 | 当前基线 | 软目标 | 硬上限 | 体积主要来源 |
| --- | --- | --- | --- | --- |
| Windows 整合版 (`win-suite`) | 110.02 MiB -> **82.07 MiB**（Host MSI 74.48 + Client MSI 7.27） | 85 MiB | 120 MiB | .NET 8 自包含运行库 + WinSDK（173.30 MiB）、编解码器（33.46 MiB）、Rust 原生包（17.58 MiB）与 ViGEmBus（6.00 MiB） |
| macOS单架构 (`mac-arm64` / `mac-x64`) | 109.99 / 113.05 MiB | 75 / 80 MiB | 125 / 130 MiB | 内嵌双架构 `PiuLinkStream.app`（Qt6/FFmpeg/SDL2）+ .NET 8 全语言资源与未裁剪调试符号 |
| Android 通用版 (`android-client`) | 28.47 MiB | 30 MiB | 38 MiB | 4 ABI 原生库 + BouncyCastle/JSch |
| Android ARM64 (`android-arm64`) | 9.32 MiB | 10 MiB | 15 MiB | 单 ABI 原生库 + R8 压缩 |
| HarmonyOS (`harmony-client`) | 37.88 MiB | 32 MiB | 45 MiB | `arm64-v8a` + `x86_64` 双 ABI `libmoonlight_nativelib.so` 未裁剪调试段 |
| iOS (`ios-client`) | 6.24 MiB | 7 MiB | 12 MiB | Xcode Release + 单架构 ARM64 + Rust 核心 |
| Linux ARM64 DEB (`linux-arm64`) | 34.01 MiB | 34 MiB | 45 MiB | .NET 自包含发布 + Qt6 接收器 |
| Linux ARM64 TAR.GZ (`linux-arm64-portable`) | 42.96 MiB | 42 MiB | 55 MiB | 同上（gzip 包） |

## 已固化的构建期瘦身标准

1. **Windows（[VendorCodecs.targets](../apps/windows-host/src/PiuLink.Host/VendorCodecs.targets) / [PiuLink.Host.Setup.wixproj](../apps/windows-host/installers/PiuLink.Host.Setup/PiuLink.Host.Setup.wixproj) / [ShareTarget 启动器](../apps/windows-host/src/PiuLink.ShareTarget/launcher/CMakeLists.txt)）**
   - 从用户 MSI 载荷排除 `*-source.tar.*`（剔除 `corresponding-source.tar.xz` 16.77 MiB 与 `primary-source.tar.xz` 2.45 MiB；对应源码按 GPLv3 第 6(d) 条随 GitHub Release / 公开仓库同级提供），由 [Test-HostInstaller.ps1](../apps/windows-host/installers/Test-HostInstaller.ps1) 断言拦截回归。
   - 通过 `ShareTarget\PiuLink.ShareTarget.exe` 原生 HostFXR 启动器复用 `INSTALLFOLDER` 的单份 .NET 8 运行时，消除与 Host 重复的 274 个运行时/WinSDK 文件（168.55 MiB），保留 `ATIPiuLabs.PiuLink.Share` MSIX 稀疏包清单，并由 [Test-HostInstaller.ps1](../apps/windows-host/installers/Test-HostInstaller.ps1) 校验 `coreclr.dll` 仅保留 1 份。
   - 统一在 `PiuLink.Host`、`PiuLink.Host.Cli` 与 `PiuLink.ShareTarget` 启用 `<SatelliteResourceLanguages>en;zh-Hans;zh-Hant</SatelliteResourceLanguages>`，裁掉多余卫星语言目录。
   - Rust `engines/rust/host`、`engines/rust/web-session`、`engines/rust/tunnel` 与 `apps/windows-client/rust-client` 启用 `[profile.release]`（`opt-level = "s"`、`lto = "thin"`、`codegen-units = 1`、`strip = "symbols"`），`piulink-web-host.exe` 由 12.93 MiB 降至 7.20 MiB，`piulink-direct.exe` 由 7.62 MiB 降至 5.11 MiB，Client MSI 由 9.64 MiB 降至 7.27 MiB。
   - 实测 0.2.264 基线验证体积从 **110.02 MiB** 降至 **82.07 MiB**（Host MSI 100.14 → 74.48 MiB；Client MSI 9.64 → 7.27 MiB；未压缩安装体积 444.74 → 231.72 MiB，601 → 327 个文件），剩余离线体积构成为 `.NET 8 + WinSDK` 173.30 MiB、编解码器 33.46 MiB、Rust 原生二进制 17.58 MiB 与 ViGEmBus 6.00 MiB；后续若需继续下探，仅需按需下载软编（`libx265.dll` 16.20 MiB + `SvtAv1Enc.dll` 5.48 MiB）或切换 Host 为 Framework-Dependent 运行时。

2. **macOS（[build-bundle.py](../apps/macos-client/installers/build-bundle.py) / [PiuLink.Mac.csproj](../apps/macos-client/src/PiuLink.Mac/PiuLink.Mac.csproj)）**
   - 单架构打包前执行 `thin_and_strip_macho`，对内嵌的 `PiuLinkStream.app` 与辅助可执行文件用 `xcrun lipo -thin <arch>` 剔除多余 CPU 架构切片，并用 `xcrun strip -S` 剥离调试符号后再签名。
   - `.csproj` 通过 `<SatelliteResourceLanguages>en;zh-Hans;zh-Hant</SatelliteResourceLanguages>` 裁掉无用卫星资源目录（macOS 与 Linux 构建同时生效）。
   - [.github/workflows/macos-preview.yml](../.github/workflows/macos-preview.yml) 校验单架构产物切片与签名完整性。

3. **Rust 共享核心与跨平台原生程序（`engines/rust/integration/portable/Cargo.toml`、`engines/rust/host/Cargo.toml`、`engines/rust/web-session/Cargo.toml`、`engines/rust/tunnel/Cargo.toml`、`apps/windows-client/rust-client/Cargo.toml`）**
   - 统一开启 `opt-level = "s"`、`lto = "thin"`、`codegen-units = 1`、`strip`（`portable` 使用 `strip = "debuginfo"` 保留跨语言 C ABI 导出符号；独立可执行端使用 `strip = "symbols"`）。

4. **Linux（[apps/linux-client/build.py](../apps/linux-client/build.py) / [build-linux-deb.py](../tools/build-linux-deb.py)）**
   - 压缩 `.tar.gz` 前对原生 ELF 二进制 `piulink-direct` 与 `engine/PiuLink-Stream` 执行 `strip --strip-unneeded`，并使用 `compresslevel=9`（与 DEB 的 `xz` 共同压低体积）。

5. **HarmonyOS（[rust-core.cmake](../apps/harmony-client/rust-core.cmake)）**
   - Release 链接启用 `-Wl,--gc-sections -Wl,--strip-debug`，配合 `portable` 的 `opt-level = "s"` + `lto = "thin"` 缩减双 ABI `.so` 体积。

6. **Android（[build.gradle](../piulink-android/app/build.gradle)）**
   - 默认提供仅含 `arm64-v8a` 的精简 APK（约 9.3 MiB），并保持 `minifyEnabled true`、`shrinkResources true`。

7. **体积极限校验脚本**
   - 运行 `pwsh ./tools/Check-PackageSizes.ps1`（可选 `-StageDirectory <目录>`）检查当前安装包相对软目标与硬上限的状态；超出硬上限直接报错失败。

## 自有机器标准发布与官网同步流程

1. Windows / Android 本地直接执行 [Publish-Release.ps1](../tools/Publish-Release.ps1)，由本机完成签名、打包、GitHub Release 创建及可选的本地安装。
2. 其余由 CI 产出的平台产物通过本机执行发布与归档，不在 GitHub Actions 上跑整包中转上传或本地全量复下载做多余重复校验。
3. 同步网站与目录数据时，更新 [catalog.js](../sites/downloads/src/catalog.js)、[Experience.jsx](../sites/downloads/src/Experience.jsx) 与 [README.md](../README.md)，运行 `node sites/downloads/tools/release-integrity.mjs --refresh` 与 `npm --prefix sites/downloads run build`，先增量原子部署至 `atipiu-vps`（`https://blog.atipiu.org/piulink/`），再推送 `main` 触发 [website.yml](../.github/workflows/website.yml) 同步 GitHub Pages 并校验双端站点。
