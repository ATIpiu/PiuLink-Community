# macOS 本地编译与免重配权限替换安装指南

在 macOS 上本地开发调试 `PiuLink.app` 时，如果直接用临时签名（ad-hoc `-`）替换 `/Applications/PiuLink.app`，macOS TCC 会认为应用身份已变化，导致**屏幕录制**、**辅助功能**、**本地网络**等权限需要重新勾选。

使用固定的本地开发证书签名并替换安装，可以保留已授予的系统权限，无需重新配置。

## 一键签名替换安装命令

将构建好的 `PiuLink.app` 放到 `/tmp/piulink-staged/PiuLink.app` 后，直接执行：

```bash
python3 /tmp/sign_install_mac.py
```

该脚本会自动完成：
1. 使用固定证书 `D45ACEE9188E3549DF069CC335BB173C2F9B1DC1` 为 `PiuLinkHost.app` 内的所有 helper 二进制、`libSvtAv1Enc.dylib`、`PiuLinkHost.app`、`piulink-direct` 和外层 `PiuLink.app` 重新签名。
2. 执行 `codesign --verify --deep --strict` 校验签名完整性。
3. 结束正在运行的 `PiuLink.app`、`PiuLinkHost` 和 `piulink-direct` 进程。
4. 用 `/tmp/piulink-staged/PiuLink.app` 替换 `/Applications/PiuLink.app` 并自动启动。

## 完整本地构建与安装流程

### 方式 A：完整打包 pure-Rust 整合包（推荐首次或跨多模块更新时）

```bash
cd /Users/wo/Documents/ChatGPT/piulink/piulink-main

OUT=/tmp/piulink-mac-pure-rust-out
rm -rf "$OUT/osx-arm64" "$OUT"/PiuLink-Mac-* "$OUT/SHA256SUMS.txt"
mkdir -p "$OUT"
ln -sfn "$HOME/Library/Caches/piulink-rust-target" "$OUT/rust-target"

python3 apps/macos-client/installers/build-bundle.py "$OUT" \
  --pure-rust \
  --runtime osx-arm64

rm -rf /tmp/piulink-staged
mkdir -p /tmp/piulink-staged
cp -R "$OUT/osx-arm64/PiuLink.app" /tmp/piulink-staged/PiuLink.app

python3 /tmp/sign_install_mac.py
```

### 方式 B：增量替换 Rust 二进制（日常快速迭代）

如果只修改了 `piulink-mac`、`PiuLinkStream`、`PiuLinkHost` 或 `piulink-direct`：

```bash
cd /Users/wo/Documents/ChatGPT/piulink/piulink-main
TARGET_DIR="$HOME/Library/Caches/piulink-rust-target"

cargo build --release --locked --target aarch64-apple-darwin \
  --bin piulink-mac --manifest-path engines/rust/apple-app/Cargo.toml \
  --target-dir "$TARGET_DIR"

cargo build --release --locked --target aarch64-apple-darwin \
  --bin PiuLinkStream --manifest-path engines/rust/integration/macos-player/Cargo.toml \
  --target-dir "$TARGET_DIR"

cargo build --release --locked --target aarch64-apple-darwin \
  --bin PiuLinkHost --manifest-path engines/rust/integration/macos-host/Cargo.toml \
  --target-dir "$TARGET_DIR"

cargo build --release --locked --target aarch64-apple-darwin \
  --bin piulink-direct --manifest-path engines/rust/tunnel/Cargo.toml \
  --target-dir "$TARGET_DIR"

rm -rf /tmp/piulink-staged
mkdir -p /tmp/piulink-staged
cp -R /Applications/PiuLink.app /tmp/piulink-staged/PiuLink.app

cp "$TARGET_DIR/aarch64-apple-darwin/release/piulink-mac" \
  /tmp/piulink-staged/PiuLink.app/Contents/MacOS/piulink-mac
cp "$TARGET_DIR/aarch64-apple-darwin/release/PiuLinkStream" \
  /tmp/piulink-staged/PiuLink.app/Contents/Helpers/PiuLinkStream.app/Contents/MacOS/PiuLinkStream
cp "$TARGET_DIR/aarch64-apple-darwin/release/PiuLinkHost" \
  /tmp/piulink-staged/PiuLink.app/Contents/Helpers/PiuLinkHost.app/Contents/MacOS/PiuLinkHost
cp "$TARGET_DIR/aarch64-apple-darwin/release/piulink-direct" \
  /tmp/piulink-staged/PiuLink.app/Contents/Helpers/piulink-direct

python3 /tmp/sign_install_mac.py
```

## `/tmp/sign_install_mac.py` 备份

`/tmp` 目录在重启后可能会被清理，如脚本丢失可重新保存到 `/tmp/sign_install_mac.py`：

```python
import os, shutil, subprocess, time

CERT = "D45ACEE9188E3549DF069CC335BB173C2F9B1DC1"
APP = "/tmp/piulink-staged/PiuLink.app"
HOST = APP + "/Contents/Helpers/PiuLinkHost.app"
BIN = HOST + "/Contents/MacOS"


def cs(*args):
    subprocess.run(["codesign", "--force", "--sign", CERT, *args], check=True)


cs("--identifier", "labs.atipiu.piulink.mac.capture", BIN + "/PiuLinkCapture")
cs("--identifier", "labs.atipiu.piulink.mac.audio-capture", BIN + "/PiuLinkAudioCapture")
cs("--identifier", "labs.atipiu.piulink.mac.clipboard", BIN + "/PiuLinkClipboard")
cs("--identifier", "labs.atipiu.piulink.mac.directory-transfer", BIN + "/PiuLinkDirectoryTransfer")
cs("--identifier", "labs.atipiu.piulink.mac.microphone", BIN + "/PiuLinkMicrophone")
cs("--identifier", "labs.atipiu.piulink.mac.virtual-display", BIN + "/PiuLinkVirtualDisplay")
cs(BIN + "/libSvtAv1Enc.dylib")
cs(HOST)
cs(APP + "/Contents/Helpers/PiuLinkStream.app")
cs(APP + "/Contents/Helpers/piulink-direct")
cs(APP)
subprocess.run(["codesign", "--verify", "--deep", "--strict", APP], check=True)

for proc in ["/Applications/PiuLink.app"]:
    subprocess.run(["pkill", "-f", proc], check=False)
for name in ["PiuLinkHost", "piulink-direct"]:
    subprocess.run(["pkill", "-x", name], check=False)
time.sleep(1)

if os.path.exists("/Applications/PiuLink.app"):
    shutil.rmtree("/Applications/PiuLink.app")
shutil.move(APP, "/Applications/PiuLink.app")
subprocess.run(["open", "-a", "/Applications/PiuLink.app"], check=True)
print("MAC_INSTALL_AND_SIGN_OK")
```
