export const repository = "https://github.com/ATIpiu/PiuLink-Community";
export const edition = {
  date: "2026-12-27",
  displayDate: "2026.12.27",
  channel: "全端纯 Rust 串流主线",
};

function published(tag, file) {
  return `${repository}/releases/download/${tag}/${file}`;
}

export const platforms = [
  {
    id: "windows",
    name: "Windows",
    packages: [
      {
        id: "win-suite",
        title: "Windows 整合版",
        role: "windows",
        description: "主套件（控制端/被控端/隧道）为纯 Rust 架构，零 .NET 依赖，后台常驻仅约 12 MB。支持普通远控和仅观看的远程演示（独立辅助工具见仓库 assist/）。",
        version: "0.7.11",
        arch: "x64",
        format: "EXE",
        bytes: 20471049,
        sha256: "63b678fdef31bfdf47d869bf4b9e144c9db588c38fb5d9fcd508476d995e3abb",
        url: published("v0.7.11", "PiuLink-v0.7.11-win-x64.exe"),
      },
      {
        id: "win-assist",
        title: "远程诊断助手",
        role: "assist",
        description: "独立临时远程排障工具（TLS 1.3 · 零驻留）。双击运行并授权后即可协助排查连接、打洞或编码异常，关闭窗口即销毁，不安装后台服务。",
        version: "0.7.2",
        arch: "x64",
        format: "EXE",
        bytes: 3290624,
        sha256: "f15918d7682d60ffbe4aa0f1b90a818a1a915308eb2a4187be7207005c8adc34",
        url: published("v0.7.2", "PiuLink-v0.7.2-assist-win-x64.exe"),
      },
    ],
  },
  {
    id: "android",
    name: "Android",
    packages: [
      {
        id: "android-client",
        title: "通用版（推荐）",
        role: "mobile",
        description: "适合手机和平板。串流之外，也可以从系统分享菜单向已配对的电脑发送文件。",
        version: "0.7.11",
        arch: "通用",
        format: "APK",
        bytes: 17887357,
        sha256: "733c5bb75ef195262f46371b55b479bb90ab932d7aa7d78403572665e367780a",
        url: published("v0.7.11", "PiuLink-v0.7.11-android-universal.apk"),
      },
      {
        id: "android-arm64",
        title: "ARM64 精简版",
        role: "mobile",
        description: "仅含 arm64-v8a，适合 64 位 ARM 设备。与通用版提供相同的串流快捷键。",
        version: "0.7.11",
        arch: "ARM64",
        format: "APK",
        bytes: 6724704,
        sha256: "d77579ba460df97957790abdca55233912ec9f8f3e5bcd3cab47c11778c8ea25",
        url: published("v0.7.11", "PiuLink-v0.7.11-android-arm64-v8a.apk"),
      },
    ],
  },
  {
    id: "macos",
    name: "macOS",
    packages: [
      {
        id: "mac-arm64", title: "Apple Silicon 整合版", role: "client",
        description: "100% 纯 Rust 架构（主被控一体），内置 VideoToolbox 原生硬解播放器与直连工具（8.37 MiB）。",
        version: "0.7.11", arch: "ARM64", format: "ZIP", bytes: 8776934,
        sha256: "f5df09f9ad17d72c37c9eb37eca196fe40afdff6e8d097b70fad541ee2864c62",
        url: published("v0.7.11", "PiuLink-v0.7.11-macos-arm64-unsigned.zip"),
      },
      {
        id: "mac-x64", title: "Intel 整合版", role: "client",
        description: "100% 纯 Rust 架构（主被控一体），内置 VideoToolbox 原生硬解播放器与直连工具（9.85 MiB）。",
        version: "0.7.3", arch: "x64", format: "ZIP", bytes: 10333407,
        sha256: "f16cf933ff355c66edeba04e4da9f01f794e4a93de5184eb8d4138074c4e3824",
        url: published("v0.7.3", "PiuLink-v0.7.3-macos-x64-unsigned.zip"),
      },
      {
        id: "mac-assist",
        title: "远程诊断助手",
        role: "assist",
        description: "独立临时远程排障工具（Apple Silicon / Intel 通用 · TLS 1.3 · 零驻留）。解压运行并授权后即可协助排查故障，退出即清理，不安装后台服务。",
        version: "0.1.0",
        arch: "Universal",
        format: "ZIP",
        bytes: 8161077,
        sha256: "c9570df019395b1d5985910ab11df480f91dcb19d092cee499c370ed2007589c",
        url: published("assist-0.1.0", "PiuLink-RemoteAssist-0.1.0-macos-universal.zip"),
      },
    ],
    note: "应用未签名、未公证，请在终端使用 `shasum -a 256 <安装包.zip>` 核对上方 SHA-256 指纹后再移除隔离属性（xattr -dr com.apple.quarantine）。已在 Apple Silicon 构建机验证 100% 纯 Rust 原生播放器与编解码探测通过。",
    source: repository + "/tree/v0.7.11/apps/macos-client",
  },
  {
    id: "ios",
    name: "iOS",
    packages: [
      {
        id: "ios-client",
        title: "iPhone / iPad 控制端",
        role: "mobile",
        description:
          "适用于 iOS / iPadOS 15 及以上。下载后须自行签名才能安装。",
        version: "0.7.11",
        arch: "ARM64",
        format: "IPA",
        bytes: 7021033,
        sha256: "2942683a808e5453071be8cca7187c0ca6928354d5547037480b2b45ca52fa19",
        url: published("v0.7.11", "PiuLink-v0.7.11-ios-arm64-unsigned.ipa"),
      },
    ],
    testNote: "iPhone 模拟器已验证桌面画面、声音和键鼠输入。实体 iPhone 和 iPad 尚未实测。",
    note: "支持 IP 直连和主机授权。VoiceOver 可读出带封面的应用名称。",
    source: repository + "/tree/v0.7.11/apps/ios-client",
  },
  {
    id: "harmony",
    name: "鸿蒙",
    packages: [
      {
        id: "harmony-client", title: "鸿蒙原生控制端", role: "mobile",
        description: "可通过 IP 核对主机并请求授权。真机安装前需自行签名。",
        version: "0.7.2", arch: "ARM64 / x86_64", format: "HAP", bytes: 32336335,
        sha256: "48b25f2055669ae9823f07309e0044941791c66c0c7830e8aa94e343e74c390c",
        url: published("v0.7.2", "PiuLink-v0.7.2-harmonyos-unsigned.hap"),
      },
    ],
    testNote: "已在 HarmonyOS 6.1.1 手机模拟器验证自定义视频尺寸及重启保存。鸿蒙实体设备尚待验证。",
    source: repository + "/tree/v0.7.2/apps/harmony-client",
  },
  {
    id: "linux",
    name: "Linux",
    packages: [
      {
        id: "linux-suite",
        title: "Linux 整合版",
        role: "linux",
        description: "纯 Rust 统一整合端（x64，3.40 MiB）。单包内置控制端 GUI、串流播放器、被控端与 P2P 隧道，零 .NET / Qt 依赖。",
        version: "0.7.11",
        arch: "x64",
        format: "DEB",
        bytes: 3569828,
        sha256: "ee958ca1fbb5e880f100156dfb588ebda6271fc03a896c4e34cd70d0e8ad2931",
        url: published("v0.7.11", "PiuLink-v0.7.11-linux-amd64.deb"),
      },
      {
        id: "linux-assist",
        title: "远程诊断助手",
        role: "assist",
        description: "独立临时远程排障工具（静态编译免依赖 · TLS 1.3 · 零驻留）。解压后在终端运行即可协助排查故障，按 Ctrl+C 退出即清理，不安装后台服务。",
        version: "0.1.0",
        arch: "x64",
        format: "TAR.GZ",
        bytes: 2013159,
        sha256: "220335b43fb70a40005a6fd900cad18e5cae107c9dde93759fd4868b8c662808",
        url: published("assist-0.1.0", "PiuLink-RemoteAssist-0.1.0-linux-x64.tar.gz"),
      },
    ],
    note: "使用 apt 安装纯 Rust 整合版即可同时获得控制端与被控端，可直接从应用菜单或命令行启动。",
    source: repository + "/tree/main/apps/linux-suite",
  },
];

export function platformFor(userAgent, touchPoints = 0) {
  if (/OpenHarmony|HarmonyOS NEXT/i.test(userAgent)) return "harmony";
  if (/Android/i.test(userAgent)) return "android";
  if (
    /iPhone|iPad|iPod/i.test(userAgent) ||
    (/Macintosh/i.test(userAgent) && touchPoints > 1)
  )
    return "ios";
  if (/Windows NT/i.test(userAgent)) return "windows";
  if (/Macintosh|Mac OS X/i.test(userAgent)) return "macos";
  if (/Linux/i.test(userAgent) && !/CrOS/i.test(userAgent)) return "linux";
  return null;
}
