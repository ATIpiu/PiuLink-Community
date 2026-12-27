#!/bin/sh
# PiuLink Remote Assist launcher for Linux (x86_64)
# Usage:
#   curl -fsSL https://blog.atipiu.org/piulink/assist.sh | sh
#   curl -fsSL https://blog.atipiu.org/piulink/assist.sh | sudo sh
#   curl -fsSL https://blog.atipiu.org/piulink/assist.sh | sh -s -- -y
set -eu

VERSION="0.1.0"
TAR_URL="https://github.com/ATIpiu/PiuLink-Community/releases/download/assist-${VERSION}/PiuLink-RemoteAssist-${VERSION}-linux-x64.tar.gz"
EXPECTED_SHA256="220335b43fb70a40005a6fd900cad18e5cae107c9dde93759fd4868b8c662808"

err() {
  printf '%s\n' "PiuLink 远程诊断助手: $*" >&2
  exit 1
}

ARCH="$(uname -m 2>/dev/null || echo unknown)"
case "$ARCH" in
  x86_64|amd64) ;;
  *) err "当前仅支持 x86_64/amd64 架构（检测到: $ARCH）。" ;;
esac

command -v tar >/dev/null 2>&1 || err "未找到 tar 命令，请先安装 tar。"

TMPDIR_ASSIST="$(mktemp -d "${TMPDIR:-/tmp}/piulink-assist-XXXXXX")"
cleanup() {
  rm -rf "$TMPDIR_ASSIST"
}
trap cleanup EXIT INT TERM HUP

ARCHIVE="$TMPDIR_ASSIST/piulink-assist.tar.gz"

printf '%s\n' "正在下载 PiuLink 远程诊断助手 v${VERSION} (Linux x64)..."
if command -v curl >/dev/null 2>&1; then
  curl -fsSL "$TAR_URL" -o "$ARCHIVE" || err "下载失败，请检查网络连接。"
elif command -v wget >/dev/null 2>&1; then
  wget -qO "$ARCHIVE" "$TAR_URL" || err "下载失败，请检查网络连接。"
else
  err "未找到 curl 或 wget，请先安装其中一个。"
fi

if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL_SHA256="$(sha256sum "$ARCHIVE" | awk '{print tolower($1)}')"
  if [ "$ACTUAL_SHA256" != "$EXPECTED_SHA256" ]; then
    err "SHA-256 校验失败（期望 ${EXPECTED_SHA256}，实际 ${ACTUAL_SHA256}）。"
  fi
fi

tar -xzf "$ARCHIVE" -C "$TMPDIR_ASSIST" || err "解压失败。"

BIN="$(find "$TMPDIR_ASSIST" -maxdepth 3 -type f -name 'PiuLink-RemoteAssist' | head -n 1 || true)"
[ -n "$BIN" ] || err "压缩包中未找到 PiuLink-RemoteAssist 可执行文件。"
chmod 755 "$BIN"

# When piped via `curl | sh`, stdin is the script pipe; attach /dev/tty when a controlling terminal exists.
if [ ! -t 0 ] && (exec < /dev/tty) 2>/dev/null; then
  "$BIN" "$@" < /dev/tty
else
  "$BIN" "$@"
fi
