---
name: piulink-release
description: PiuLink 全平台统一版本发布标准手册（正向上线流程）。涵盖六端版本同步递增、本地预检、Windows/Android/Linux/macOS/iOS/HarmonyOS 及远程协助助手并行构建、统一 GitHub Release 上传、分块索引生成与离线 Ed25519 签名、官网（VPS + GitHub Pages + README）同步、夸克网盘归档、用户文档/客服知识库同步，以及全端同源正式安装包从零覆盖安装验收。用户要求发布新版本、打包上传、同步官网或夸克网盘时触发。
---

# PiuLink 全平台标准发布手册

本 Skill 提供 PiuLink 全端纯 Rust 跨平台版本的标准发布路径。按以下 7 个阶段顺序推进，即可一次性完成全平台构建、GitHub Release、增量更新签名、官网发布、夸克网盘归档与全端同源安装包覆盖安装验收。

## 环境准备（一次性配齐 PATH）

在 Windows 本机构建前，将常用工具链前置到当前 PowerShell 会话：

```powershell
$env:JAVA_HOME = "C:\Program Files\Eclipse Adoptium\jdk-21.0.12.8-hotspot"
$env:PATH = "$env:JAVA_HOME\bin;C:\Program Files\PowerShell\7;C:\Users\15227\.cargo\bin;C:\Users\15227\.hub\runtimes\python;C:\Users\15227\AppData\Local\Microsoft\WinGet\Packages\Kitware.CMake_Microsoft.Winget.Source_8wekyb3d8bbwe\cmake-4.4.3-windows-x86_64\bin;" + $env:PATH
$env:PIULINK_RUST_CACHE_ROOT = "C:\Users\15227\Documents\Codex\PiuLink\work\.rust-target-cache"
```

---

## Step 1 — 一键统一递增六端版本号（保持已发布 tag 不可变）

每次发布或重新打包时，使用统一脚本原子递增语义化版本号（如 `0.7.3` → `0.7.4`），先用 `-DryRun` 预演再正式写入：

```powershell
pwsh ./tools/Bump-Version.ps1 -Version X.Y.Z -DryRun
pwsh ./tools/Bump-Version.ps1 -Version X.Y.Z
```

脚本会一次性同步全部 14 处版本配置（含 Windows Host/Client/MSI、Linux Suite 4 处、macOS 2 处、Android `versionName` + `versionCode`、iOS `MARKETING_VERSION`、HarmonyOS `piulink.patch`）。如需单独指定 iOS 构建号，可附加 `-IosBuildNumber <N>`。

---

## Step 2 — 本地预检、真机验收门禁与双仓推送

1. 运行项目门禁：
   ```powershell
   pwsh ./tools/Check-Project.ps1
   ```
2. 执行受改动模块的针对性编译与测试（Windows Client/Host、Android、macOS、Linux），并按 [`skills/piulink-device-verify/SKILL.md`](../piulink-device-verify/SKILL.md) 完成四端真机实测与联调（含 CPU 占用、崩溃日志、关键安全与功能回归验收）。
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
2. **macOS（本机 M4 Mac mini 本地编译）**：
   优先直接通过 `ssh mac`（`atipiu@192.168.1.46`，已配置 Xcode CLT 16.2 + Rust + `zstandard`）同步源码并本地编译打包：
   ```bash
   cd ~/piulink-build
   python3 apps/macos-client/installers/build-bundle.py ~/piulink-build/out-mac --runtime osx-arm64
   ```
   完成后用 `scp` 拉回 `PiuLink-Mac-X.Y.Z-osx-arm64-unsigned.zip` 并按统一命名归集。如本机 Mac 暂不可用或需额外交叉构建 `x64`，再按需回退到 GitHub Actions `macos-preview.yml`。
3. **iOS（本机 M4 Mac mini 本地构建，纳入常规发版）**：
   M4 Mac mini（`ssh mac`，已装 Xcode 16.4 + iOS 18.5 SDK + `aarch64-apple-ios` / `aarch64-apple-ios-sim` / `x86_64-apple-ios` Rust 目标）直接本地编译并校验无签名 arm64 IPA（不依赖远端 `ios-preview.yml`）：
   ```bash
   cd ~/piulink-build
   bash apps/ios-client/build-local-ipa.sh ~/piulink-build/out-ios
   ```
   完成后用 `scp` 拉回 `PiuLink-iOS-X.Y.Z-arm64-unsigned.ipa`，按统一命名 `PiuLink-vX.Y.Z-ios-arm64-unsigned.ipa` 归集并随同版本发布至 GitHub Release、更新索引、官网与夸克网盘。如本机 Mac 暂不可用，再按需回退到 GitHub Actions `ios-preview.yml`。
4. **HarmonyOS 与远程诊断助手**：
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

## Step 5 — 软件内更新索引（分块索引、离线 Ed25519 签名与线上回查）

1. 使用 `update-release-catalog.py` 直接读取本地已校验产物目录，自动生成全部分块索引（`updates/maps/*.gz`）、更新 `updates/channels.json` 并用本机离线私钥（`~/.piulink-keys/update-signing-ed25519.pkcs8.b64`）签署 `updates/channels.json.sig`：
   ```powershell
   python tools/update-release-catalog.py --local-dir "work\release-run-X.Y.Z\unified-vX.Y.Z" --require-signature vX.Y.Z
   ```
2. 运行客户端验签单测确认更新目录签名有效：
   ```powershell
   cargo test --manifest-path engines/rust/tunnel/Cargo.toml --lib real_channels_json_signature_is_valid
   ```
3. 提交 `updates/` 目录变更（`channels.json`、`channels.json.sig`、`maps/*.gz`）并同步推送至 `origin/main` 与 `community/main`：
   ```powershell
   git add updates/channels.json updates/channels.json.sig updates/maps
   git commit -m "chore(updates): publish vX.Y.Z chunk maps and signed channels.json"
   git push origin HEAD:main
   git push community HEAD:main
   ```
4. **双官方更新镜像节点即时同步**：`atipiu-vps`（`https://piulink.atipiu.org:8443/updates/`，源为 GitHub Raw）与 `ali-47`（`https://47.93.41.226:8443/updates/`，源为 `piulink.atipiu.org:8443`）均部署了 `piulink-update-mirror.timer`（每 5 分钟自动刷新）。推送 `updates/` 后可依次立即触发一次同步，使双节点与最新 `channels.json`、`channels.json.sig` 及分块索引即时生效：
   ```powershell
   ssh -o BatchMode=yes atipiu-vps "systemctl start piulink-update-mirror.service"
   ssh -o BatchMode=yes ali-47 "systemctl start piulink-update-mirror.service"
   ```
5. **三源回查与端内更新实测**：确认 GitHub Raw、`piulink.atipiu.org:8443`、`47.93.41.226:8443` 三处均已返回 `X.Y.Z` 且字节长度一致，双官方节点对 `/updates/channels.json` 与 `/updates/channels.json.sig` 均返回 `Access-Control-Allow-Origin: *`（供 macOS/iOS WebView 直接拉取），并用本机 `piulink-direct.exe update check` 实测各已发布渠道均能通过 Ed25519 验签并识别出 `X.Y.Z`：
   ```powershell
   foreach ($u in @(
     'https://raw.githubusercontent.com/ATIpiu/PiuLink-Community/main/updates/channels.json',
     'https://piulink.atipiu.org:8443/updates/channels.json',
     'https://47.93.41.226:8443/updates/channels.json'
   )) {
     $c = Invoke-RestMethod -Uri $u
     "$u => win=$($c.'win-suite'.version) android=$($c.'android-client'.version) mac=$($c.'mac-arm64'.version) linux=$($c.'linux-suite'.version)"
   }
   curl.exe -sS -I https://piulink.atipiu.org:8443/updates/channels.json | Select-String "HTTP/|Content-Length|Access-Control-Allow-Origin"
   curl.exe -sS -I https://47.93.41.226:8443/updates/channels.json | Select-String "HTTP/|Content-Length|Access-Control-Allow-Origin"
   & "C:\Program Files\ATIPiu Labs\PiuLink Client\piulink-direct.exe" update check win-suite 0.7.0
   ```

---

## Step 6 — 同步公告、官网、README、夸克网盘与客服知识库

1. **端内/官网发布公告（`sites/downloads/static/announcements.json`）**：
   - 将 `items` 更新为最新一条 `vX.Y.Z` 公告（携带稳定 `"id": "release-X.Y.Z"`，替换旧版本发布公告，避免历史版本公告堆积多条弹出），补齐默认简体中文、`locales.en` 与 `locales.zh-TW` 三语 `title` / `body`，写明本次更新平台、核心修复与暂未补发平台；
   - 校验 JSON 合法性并单独提交推送该文件（`Publish-PublicSurfaces.ps1` 的自动暂存列表暂不包含 `announcements.json`）：
     ```powershell
     git add sites/downloads/static/announcements.json
     git commit -m "chore(release): add vX.Y.Z announcement"
     git push origin HEAD:main
     git push community HEAD:main
     ```
2. **官网（VPS + GitHub Pages）与 `README.md`**：
   - 如需更新 `win-assist` 等条目，先在 `sites/downloads/src/catalog.js` 同步版本与链接；
   - 确认 `atipiu-vps` 根分区有充足可用空间后执行：
     ```powershell
     pwsh ./tools/Publish-PublicSurfaces.ps1 -SkipPull -ReleaseSlug vX.Y.Z
     ```
   - 确认 `website.yml` 部署通过，`node sites/downloads/tools/check-live-seo.mjs` 在双端验证通过，并回查双端公告接口均返回 `vX.Y.Z`：
     - `https://blog.atipiu.org/piulink/announcements.json`
     - `https://atipiu.github.io/PiuLink-Community/announcements.json`
   - 将最终提交同步推至 `origin/main` 与 `community/main`。
3. **夸克网盘归档**：
   - 直接复用同批次统一命名目录（`work/release-run-X.Y.Z/unified-vX.Y.Z/`），运行：
     ```powershell
     node tools/archive-quark-release.cjs "work\release-run-X.Y.Z\unified-vX.Y.Z"
     ```
   - 脚本会自动将新版上传至「00 最新版本」，并将旧版安全迁移至「01 历史版本/<平台>」。
4. **用户文档与客服知识库同步**：
   - 如有功能或界面变化，同步更新 `docs/user-guide/` 与 `../piulink-support/knowledge/`，并部署最新知识库至 `192.168.1.30:~/piulink-support/knowledge/`。

---

## Step 7 — 全端同源正式安装包覆盖安装与运行态验收（必做）

每次发布或提交发布时，**所有已接入平台必须直接取用本次发布同源的正式安装包（`work/release-run-X.Y.Z/unified-vX.Y.Z/`，与上传至 GitHub Release 及 `SHA256SUMS.txt` 完全一致的包），从零开始执行完整覆盖安装**，直接验证最终用户拿到的正式安装包安装与运行链路：

1. **Windows（`ATIPIU-5090` 本机）**：
   - 直接运行本次发布的 WiX Burn 整合包覆盖安装（含 Host MSI + Client MSI）：
     ```powershell
     Start-Process -Wait -FilePath "work\release-run-X.Y.Z\unified-vX.Y.Z\PiuLink-vX.Y.Z-win-x64.exe" -ArgumentList "/install", "/quiet", "/norestart"
     ```
   - 如本机当前处于交互验收场景，也可直接启动该安装包完成覆盖安装。完成后核验服务运行状态、安装目录文件版本与主界面显示版本均为 `X.Y.Z`。
2. **Android（平板 `M367FC`）**：
   - 直接覆盖安装本次发布的同源正式 APK：
     ```powershell
     adb -s 04029091C2A03540 install -r "work\release-run-X.Y.Z\unified-vX.Y.Z\PiuLink-vX.Y.Z-android-arm64-v8a.apk"
     ```
   - 核验 `adb -s 04029091C2A03540 shell dumpsys package com.piulink.client`（以实际包名为准）中的 `versionName` 为 `X.Y.Z`、启动无异常。
3. **macOS（`mac` / `192.168.1.46`）**：
   - 将本次发布的同源压缩包传至远端，退出旧进程后完整解压并覆盖安装 `/Applications/PiuLink.app`，再按标准 `LaunchAgent` / `open -W /Applications/PiuLink.app` 拉起：
     ```bash
     scp "work/release-run-X.Y.Z/unified-vX.Y.Z/PiuLink-vX.Y.Z-macos-arm64-unsigned.zip" mac:/tmp/
     ssh mac 'set -e; rm -rf /tmp/piulink-install && mkdir -p /tmp/piulink-install; unzip -oq /tmp/PiuLink-vX.Y.Z-macos-arm64-unsigned.zip -d /tmp/piulink-install; pkill -f "/Applications/PiuLink.app" || true; rm -rf /Applications/PiuLink.app; ditto /tmp/piulink-install/PiuLink.app /Applications/PiuLink.app; open -W /Applications/PiuLink.app &'
     ```
   - 核对 `/Applications/PiuLink.app/Contents/Info.plist` 的 `CFBundleShortVersionString` 为 `X.Y.Z`，以及 `PiuLinkHost` 进程与 CPU 占用正常。
4. **Linux（`atipiu-home-lan` / `192.168.1.30`）**：
   - 将本次发布的同源 `.deb` 安装包传至远端并直接执行覆盖安装：
     ```bash
     scp "work/release-run-X.Y.Z/unified-vX.Y.Z/PiuLink-vX.Y.Z-linux-amd64.deb" atipiu-home-lan:/tmp/
     ssh atipiu-home-lan 'sudo dpkg -i /tmp/PiuLink-vX.Y.Z-linux-amd64.deb && systemctl --user restart piulink-host.service'
     ```
   - 核对已安装 deb 包版本（`dpkg-query -W -f='${Version}\n' piulink-suite`）、可执行文件版本及 `piulink-host.service` 运行态均为 `X.Y.Z`。
5. **iOS（本机 M4 Mac mini iOS 模拟器必验）**：
   - 每次包含 iOS 发版时，除产出同源无签名 `PiuLink-vX.Y.Z-ios-arm64-unsigned.ipa` 外，**必须**使用同源准备好的 Xcode 工程（`~/piulink-build/out-ios/iphone/Moonlight.xcodeproj`）编译 `iphonesimulator` 版本并在 M4 Mac mini 的 iOS 模拟器（优先复用已启动 `(Booted)` 的 iPhone 模拟器，否则再从 `available` 中选取并启动）上实际安装、冷启动，脚本显式断言构建态与安装态 `CFBundleShortVersionString` 均等于 `EXPECTED_VERSION`、启动等待后在模拟器命名空间内断言进程存活，并截屏作为主界面渲染的辅助目视证据：
     ```bash
     ssh mac 'set -e
     EXPECTED_VERSION="X.Y.Z"
     SIM_UDID=$(xcrun simctl list devices available | grep -m1 -E "iPhone.*\(Booted\)" | sed -E "s/.*\(([0-9A-F-]+)\).*/\1/" || true)
     if [ -z "$SIM_UDID" ]; then
       SIM_UDID=$(xcrun simctl list devices available | grep -m1 "iPhone" | sed -E "s/.*\(([0-9A-F-]+)\).*/\1/")
     fi
     [ -n "$SIM_UDID" ] || { echo "No available iPhone simulator found" >&2; exit 1; }
     xcrun simctl boot "$SIM_UDID" 2>/dev/null || true
     cd ~/piulink-build/out-ios/iphone
     xcodebuild -project Moonlight.xcodeproj -scheme Moonlight -configuration Release -sdk iphonesimulator -destination "id=$SIM_UDID" -derivedDataPath ~/piulink-build/out-ios/sim-derived CODE_SIGNING_ALLOWED=NO build
     APP_PATH="$HOME/piulink-build/out-ios/sim-derived/Build/Products/Release-iphonesimulator/Moonlight.app"
     BUNDLE_ID=$(plutil -extract CFBundleIdentifier raw "$APP_PATH/Info.plist")
     BUILT_VERSION=$(plutil -extract CFBundleShortVersionString raw "$APP_PATH/Info.plist")
     [ "$BUILT_VERSION" = "$EXPECTED_VERSION" ] || { echo "Built version mismatch: got $BUILT_VERSION, expected $EXPECTED_VERSION" >&2; exit 1; }
     xcrun simctl terminate "$SIM_UDID" "$BUNDLE_ID" 2>/dev/null || true
     xcrun simctl install "$SIM_UDID" "$APP_PATH"
     INSTALLED_APP_PATH=$(xcrun simctl get_app_container "$SIM_UDID" "$BUNDLE_ID" app)
     INSTALLED_VERSION=$(plutil -extract CFBundleShortVersionString raw "$INSTALLED_APP_PATH/Info.plist")
     [ "$INSTALLED_VERSION" = "$EXPECTED_VERSION" ] || { echo "Installed version mismatch: got $INSTALLED_VERSION, expected $EXPECTED_VERSION" >&2; exit 1; }
     xcrun simctl launch "$SIM_UDID" "$BUNDLE_ID"
     sleep 4
     xcrun simctl spawn "$SIM_UDID" launchctl list | awk '$1 ~ /^[0-9]+$/ && $3 ~ /labs\.atipiu\.piulink\.ios/ { found=1 } END { exit !found }' || { echo "App process not alive in simulator (no active numeric PID)" >&2; exit 1; }
     xcrun simctl io "$SIM_UDID" screenshot /tmp/ios-sim-verify.png'
     ```
   - 确认上述版本断言与进程存活断言（`xcrun simctl spawn "$SIM_UDID" launchctl list | awk '$1 ~ /^[0-9]+$/ && $3 ~ /labs\.atipiu\.piulink\.ios/ { found=1 } END { exit !found }'`，核验第 1 列为有效数字 PID 而非 `-`）均通过后，拉回 `/tmp/ios-sim-verify.png` 作为辅助目视证据确认主界面、九位远控码/记住密码等核心交互区域渲染正常，方可视为 iOS 验收通过。
6. **HarmonyOS（当期已发版且设备或模拟器已接入时）**：
   - 同样直接取用 `unified-vX.Y.Z/` 中的同源 `.hap` 执行覆盖安装，并核验应用版本与启动状态。
7. **签收核验**：
   - **正式安装包校验（Windows / Android / macOS / Linux / HarmonyOS 及 iOS 正式无签名 `iphoneos` IPA）**：确认各端实际安装或发布的正式包与本次 Release 标签 `vX.Y.Z` 及 `SHA256SUMS.txt` 校验和完全一致，并在发布结论中逐端列明包名、版本号与运行状态。
   - **iOS 模拟器验收（独立于 IPA 哈希）**：因模拟器产物使用 `iphonesimulator` SDK 与架构，无法与正式 `iphoneos` IPA 的 `SHA256SUMS.txt` 校验和一致；需单独记录同源源码 commit、构建态与安装态版本号（`X.Y.Z`）、模拟器进程存活断言结果及主界面截图证据。
