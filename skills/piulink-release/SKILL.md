---
name: piulink-release
description: PiuLink 全平台统一版本发布标准手册（正向上线流程）。涵盖六端版本同步递增、本地预检、Windows/Android/Linux/macOS/iOS/HarmonyOS 及远程协助助手并行构建、统一 GitHub Release 上传、分块索引生成与离线 Ed25519 签名、官网（VPS + GitHub Pages + README）同步、夸克网盘归档以及用户文档/客服知识库同步。用户要求发布新版本、打包上传、同步官网或夸克网盘时触发。
---

# PiuLink 全平台标准发布手册

本 Skill 提供 PiuLink 全端纯 Rust 跨平台版本的标准发布路径。按以下 6 个阶段顺序推进，即可一次性完成全平台构建、GitHub Release、增量更新签名、官网发布与夸克网盘归档。

## 环境准备（一次性配齐 PATH）

在 Windows 本机构建前，将常用工具链前置到当前 PowerShell 会话：

```powershell
$env:JAVA_HOME = "C:\Program Files\Eclipse Adoptium\jdk-21.0.12.8-hotspot"
$env:PATH = "$env:JAVA_HOME\bin;C:\Program Files\PowerShell\7;C:\Users\15227\.cargo\bin;C:\Users\15227\.hub\runtimes\python;C:\Users\15227\AppData\Local\Microsoft\WinGet\Packages\Kitware.CMake_Microsoft.Winget.Source_8wekyb3d8bbwe\cmake-4.4.3-windows-x86_64\bin;" + $env:PATH
$env:PIULINK_RUST_CACHE_ROOT = "C:\Users\15227\Documents\Codex\PiuLink\work\.rust-target-cache"
```

---

## Step 1 — 统一递增六端版本号（保持已发布 tag 不可变）

每次发布或重新打包时，统一递增语义化版本号（如 `0.7.0` → `0.7.1`），并同步更新以下各端版本配置，确保包内版本高于历史版本且与 Release 标签一致：

| 平台 | 文件路径 | 同步字段 |
| --- | --- | --- |
| Windows Host | `apps/windows-host/rust-host/Cargo.toml` | `version = "X.Y.Z"` |
| Windows Client | `apps/windows-client/rust-client/installer-version.txt`、`apps/windows-client/rust-client/Cargo.toml` | `X.Y.Z` / `version = "X.Y.Z"` |
| Windows Host MSI 默认值 | `apps/windows-host/installers/PiuLink.Host.Setup/PiuLink.Host.Setup.wixproj` | `PiuLinkRustHostVersion` |
| Android | `piulink-android/app/build.gradle` | `versionName "X.Y.Z"` 与递增的 `versionCode` |
| Linux Suite | `apps/linux-suite/VERSION`、`apps/linux-host/rust-host/Cargo.toml`、`apps/linux-client/rust-client/Cargo.toml`、`apps/linux-suite/rust-suite/Cargo.toml` | `X.Y.Z` / `version = "X.Y.Z"` |
| macOS | `apps/macos-client/VERSION`、`engines/rust/apple-app/Cargo.toml` | `X.Y.Z` / `version = "X.Y.Z"` |
| iOS | `apps/ios-client/prepare.py` | `MARKETING_VERSION = X.Y.Z;` 与递增的 `CURRENT_PROJECT_VERSION` |
| HarmonyOS | `apps/harmony-client/piulink.patch` | `"versionName": "X.Y.Z"` 与递增的 `"versionCode"` |

---

## Step 2 — 本地预检与双仓推送

1. 运行项目门禁：
   ```powershell
   pwsh ./tools/Check-Project.ps1
   ```
2. 运行受改动模块的针对性校验（如 `cargo test`、补丁 `git apply --stat`、Android Gradle Release 单测）。
3. 提交并同步推送至 `origin/main` 与 `community/main`：
   ```powershell
   git push origin main
   git push community main
   ```

---

## Step 3 — 全平台并行产出正式安装包

1. **Windows / Android / Linux（本地 + `atipiu-home-lan` 并行）**：
   ```powershell
   pwsh ./tools/Publish-Release.ps1 -All -SkipGitHub -SkipSite -SkipVps -SkipQuark -SkipPush
   ```
   - **Windows**：经 `Build-Client.ps1`（完整产出 `PiuLink.Client.Rust.exe`、`PiuLink-Stream-Rust.exe`、`piulink.exe`）与 `Build-WindowsSuite.ps1` 产出包含 Host MSI + Client MSI 的完整 WiX Burn 整合包 `PiuLink-Windows-X.Y.Z-win-x64.exe`（核验含 `.wixburn` 节、`FileDescription = 'PiuLink Windows'`、`ProductVersion = X.Y.Z`）。
   - **Android**：使用 JDK 21 产出正式签名的 `universal` 与 `arm64-v8a` APK。
   - **Linux**：在 `atipiu-home-lan` 产出包含全套 5 个纯 Rust 二进制的 `piulink-suite_X.Y.Z_amd64.deb`。
2. **macOS / iOS（GitHub Actions 并行）**：
   ```powershell
   gh workflow run macos-preview.yml -R ATIpiu/PiuLink-Community --ref main
   gh workflow run ios-preview.yml -R ATIpiu/PiuLink-Community --ref main
   ```
   待构建完成后使用 `gh run download <RUN_ID> -R ATIpiu/PiuLink-Community -D <目录>` 下载 `macos-arm64`、`macos-x64` 与 `ios-arm64` 产物。
3. **HarmonyOS 与远程诊断助手**：
   - 归集最新验证的 HarmonyOS `.hap`；
   - 如远程协助助手有更新，归集 `../piulink-support/assist/client-rust/target/release/piulink-remote-assist.exe`。

---

## Step 4 — 归集统一命名并发布 GitHub Release

按简洁命名 `<项目>-v<版本>-<平台>.<后缀>` 将全平台产物归集到 `work/release-run-X.Y.Z/unified-vX.Y.Z/` 并生成 `SHA256SUMS.txt`：

- `PiuLink-vX.Y.Z-win-x64.exe`
- `PiuLink-vX.Y.Z-assist-win-x64.exe`（如有协助助手更新）
- `PiuLink-vX.Y.Z-android-universal.apk`
- `PiuLink-vX.Y.Z-android-arm64-v8a.apk`
- `PiuLink-vX.Y.Z-macos-arm64-unsigned.zip`
- `PiuLink-vX.Y.Z-macos-x64-unsigned.zip`
- `PiuLink-vX.Y.Z-ios-arm64-unsigned.ipa`
- `PiuLink-vX.Y.Z-linux-amd64.deb`
- `PiuLink-vX.Y.Z-harmonyos-unsigned.hap`
- `SHA256SUMS.txt`

在 `ATIpiu/PiuLink-Community` 创建单一正式 Release 并设为 Latest：

```powershell
$files = Get-ChildItem -Path "work\release-run-X.Y.Z\unified-vX.Y.Z" -File | Select-Object -ExpandProperty FullName
gh release create vX.Y.Z @files -R ATIpiu/PiuLink-Community --target main --title "PiuLink vX.Y.Z" --notes-file "work\release-run-X.Y.Z\release-notes.md" --latest
```

---

## Step 5 — 生成分块索引与离线 Ed25519 签名

1. 使用 `update-release-catalog.py` 直接读取本地已校验产物目录，自动生成全部分块索引（`updates/maps/*.gz`）、更新 `updates/channels.json` 并用本机离线私钥（`~/.piulink-keys/update-signing-ed25519.pkcs8.b64`）签署 `updates/channels.json.sig`：
   ```powershell
   python tools/update-release-catalog.py --local-dir "work\release-run-X.Y.Z\unified-vX.Y.Z" --require-signature vX.Y.Z
   ```
2. 运行客户端验签单测确认更新目录签名有效：
   ```powershell
   cargo test --manifest-path engines/rust/tunnel/Cargo.toml --lib real_channels_json_signature_is_valid
   ```
3. 提交 `updates/` 目录变更。

---

## Step 6 — 同步官网、README、夸克网盘与客服知识库

1. **官网（VPS + GitHub Pages）与 `README.md`**：
   - 如需更新 `win-assist` 等条目，先在 `sites/downloads/src/catalog.js` 同步版本与链接；
   - 确认 `atipiu-vps` 根分区有充足可用空间后执行：
     ```powershell
     pwsh ./tools/Publish-PublicSurfaces.ps1 -SkipPull -ReleaseSlug vX.Y.Z
     ```
   - 确认 `website.yml` 部署通过，且 `node sites/downloads/tools/check-live-seo.mjs` 在 `https://blog.atipiu.org/piulink/` 与 `https://atipiu.github.io/PiuLink-Community/` 双端均验证通过；
   - 将最终提交同步推至 `origin/main` 与 `community/main`。
2. **夸克网盘归档**：
   - 将同批次产物按归档命名放入 `work/release-run-X.Y.Z/quark-vX.Y.Z/`（`PiuLink-Windows-X.Y.Z-win-x64.exe`、`PiuLink-Android-X.Y.Z-nonRoot-universal-release.apk`、`PiuLink-Android-X.Y.Z-nonRoot-arm64-v8a-release.apk`、`PiuLink-Mac-X.Y.Z-osx-arm64-unsigned.zip`、`PiuLink-Mac-X.Y.Z-osx-x64-unsigned.zip`、`PiuLink-iOS-X.Y.Z-arm64-unsigned.ipa`、`piulink-suite_X.Y.Z_amd64.deb`、`PiuLink-HarmonyOS-X.Y.Z-unsigned.hap` + `SHA256SUMS.txt`），运行：
     ```powershell
     node tools/archive-quark-release.cjs "work\release-run-X.Y.Z\quark-vX.Y.Z"
     ```
   - 脚本会自动将新版上传至「00 最新版本」，并将旧版安全迁移至「01 历史版本/<平台>」。
3. **用户文档与客服知识库**：
   - 如有功能或界面变化，同步更新 `docs/user-guide/` 与 `../piulink-support/knowledge/`，并部署最新知识库至 `192.168.1.30:~/piulink-support/knowledge/`。
