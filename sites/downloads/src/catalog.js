export const repository = "https://github.com/ATIpiu/PiuLink-Community";
export const edition = {
  date: "2026-12-18",
  displayDate: "2026.12.18",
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
        description: "纯 Rust 架构，包含控制端和被控端，零 .NET 依赖，后台常驻仅约 12 MB。支持普通远控和仅观看的远程演示。",
        version: "0.2.325",
        arch: "x64",
        format: "EXE",
        bytes: 19424025,
        url: published("windows-0.2.325", "PiuLink-Windows-0.2.325-win-x64.exe"),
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
        version: "0.3.407",
        arch: "通用",
        format: "APK",
        bytes: 27083613,
        url: published("android-0.3.407", "PiuLink-Android-0.3.407-nonRoot-universal-release.apk"),
      },
      {
        id: "android-arm64",
        title: "ARM64 精简版",
        role: "mobile",
        description: "仅含 arm64-v8a，适合 64 位 ARM 设备。与通用版提供相同的串流快捷键。",
        version: "0.3.407",
        arch: "ARM64",
        format: "APK",
        bytes: 9299876,
        url: published("android-0.3.407", "PiuLink-Android-0.3.407-nonRoot-arm64-v8a-release.apk"),
      },
    ],
  },
  {
    id: "macos",
    name: "macOS",
    packages: [
      {
        id: "mac-arm64", title: "Apple Silicon 控制端", role: "client",
        description: "100% 纯 Rust 架构，内置 VideoToolbox 原生硬解播放器与直连工具（仅 7.35 MiB）。",
        version: "0.1.45", arch: "ARM64", format: "ZIP", bytes: 75647698,
        url: published("macos-0.1.45", "PiuLink-Mac-0.1.45-osx-arm64-unsigned.zip"),
      },
      {
        id: "mac-x64", title: "Intel 控制端", role: "client",
        description: "100% 纯 Rust 架构，内置 VideoToolbox 原生硬解播放器与直连工具（仅 8.84 MiB）。",
        version: "0.1.45", arch: "x64", format: "ZIP", bytes: 83253547,
        url: published("macos-0.1.45", "PiuLink-Mac-0.1.45-osx-x64-unsigned.zip"),
      },
    ],
    note: "应用未签名、未公证。已在 Apple Silicon 构建机验证 100% 纯 Rust 原生播放器与编解码探测通过。",
    source: repository + "/tree/macos-0.1.45/apps/macos-client",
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
        version: "0.1.24",
        arch: "ARM64",
        format: "IPA",
        bytes: 6679802,
        url: published("ios-0.1.24", "PiuLink-iOS-0.1.24-arm64-unsigned.ipa"),
      },
    ],
    testNote: "iPhone 模拟器已验证桌面画面、声音和键鼠输入。实体 iPhone 和 iPad 尚未实测。",
    note: "支持 IP 直连和主机授权。VoiceOver 可读出带封面的应用名称。",
    source: repository + "/tree/ios-0.1.24/apps/ios-client",
  },
  {
    id: "harmony",
    name: "鸿蒙",
    packages: [
      {
        id: "harmony-client", title: "鸿蒙原生控制端", role: "mobile",
        description: "可通过 IP 核对主机并请求授权。真机安装前需自行签名。",
        version: "0.1.27", arch: "ARM64 / x86_64", format: "HAP", bytes: 66999002,
        url: published("harmony-0.1.27", "PiuLink-HarmonyOS-0.1.27-unsigned.hap"),
      },
    ],
    testNote: "已在 HarmonyOS 6.1.1 手机模拟器验证自定义视频尺寸及重启保存。鸿蒙实体设备尚待验证。",
    source: repository + "/tree/harmony-0.1.27/apps/harmony-client",
  },
  {
    id: "linux",
    name: "Linux",
    packages: [
      {
        id: "linux-suite",
        title: "Linux 整合版",
        role: "linux",
        description: "纯 Rust 统一整合端（x64，2.99 MiB）。单包内置控制端 GUI、串流播放器、被控端与 P2P 隧道，零 .NET / Qt 依赖。",
        version: "0.2.7",
        arch: "x64",
        format: "DEB",
        bytes: 3147232,
        url: published("linux-suite-0.2.7", "piulink-suite_0.2.7_amd64.deb"),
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
