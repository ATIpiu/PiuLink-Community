export const repository = "https://github.com/ATIpiu/PiuLink-Community";
export const edition = {
  date: "2026-11-30",
  displayDate: "2026.11.30",
  channel: "Sunshine 整合主线 · 公开预览",
};

function published(tag, file) {
  return `${repository}/releases/download/${tag}/${file}`;
}
export function unixDownload(file) {
  return published("unix-harmony-updates-2026.11.27", file);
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
        description: "包含控制端和被控端。主人可仅允许本次，也可验证后信任设备。未配置 Windows Hello 的电脑支持本机点击确认。",
        version: "0.2.193",
        arch: "x64",
        format: "EXE",
        bytes: 95384054,
        url: published("windows-0.2.193", "PiuLink-Windows-0.2.193-win-x64-compact.exe"),
        standard: { format: "EXE", bytes: 121020214, url: published("windows-0.2.193", "PiuLink-Windows-0.2.193-win-x64.exe") },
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
        description: "支持四种 CPU 架构。可调整底部快捷键和虚拟键盘布局，主机审批超时后可重新连接。",
        version: "0.3.304",
        arch: "通用",
        format: "APK",
        bytes: 60800097,
        url: published("android-0.3.304", "PiuLink-Android-0.3.304-nonRoot-universal-release.apk"),
      },
      {
        id: "android-arm64",
        title: "ARM64 精简版",
        role: "mobile",
        description: "仅含 arm64-v8a，适合 64 位 ARM 设备。与通用版提供相同的串流快捷键。",
        version: "0.3.304",
        arch: "ARM64",
        format: "APK",
        bytes: 18801946,
        url: published("android-0.3.304", "PiuLink-Android-0.3.304-nonRoot-arm64-v8a-release.apk"),
      },
    ],
  },
  {
    id: "macos",
    name: "macOS",
    packages: [
      {
        id: "mac-arm64", title: "Apple Silicon 控制端", role: "client",
        description: "适用于 M 系列 Mac，内置串流接收引擎和直连工具。",
        version: "0.1.14", arch: "ARM64", format: "ZIP", bytes: 104802753,
        url: published("macos-0.1.14", "PiuLink-Mac-0.1.14-osx-arm64-unsigned.zip"),
      },
      {
        id: "mac-x64", title: "Intel 控制端", role: "client",
        description: "适用于 Intel Mac，内置串流接收引擎和直连工具。",
        version: "0.1.14", arch: "x64", format: "ZIP", bytes: 106787334,
        url: published("macos-0.1.14", "PiuLink-Mac-0.1.14-osx-x64-unsigned.zip"),
      },
    ],
    note: "应用未签名、未公证。已在 macOS 构建机验证接收器可启动，个人 Mac 的桌面与音频尚待实测。",
    source: repository + "/tree/macos-0.1.14/apps/macos-client",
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
        version: "0.1.6",
        arch: "ARM64",
        format: "IPA",
        bytes: 7330690,
        url: published("ios-0.1.6", "PiuLink-iOS-0.1.6-arm64-unsigned.ipa"),
      },
    ],
    testNote: "iPhone 模拟器已验证桌面画面、声音和键鼠输入。实体 iPhone 和 iPad 尚未实测。",
    note: "支持 IP 直连和主机授权。VoiceOver 可读出带封面的应用名称。",
    source: repository + "/tree/ios-0.1.6/apps/ios-client",
  },
  {
    id: "harmony",
    name: "鸿蒙",
    packages: [
      {
        id: "harmony-client", title: "鸿蒙原生控制端", role: "mobile",
        description: "可通过 IP 核对主机并请求授权。真机安装前需自行签名。",
        version: "0.1.11", arch: "ARM64 / x86_64", format: "HAP", bytes: 32988011,
        url: published("harmony-0.1.11", "PiuLink-HarmonyOS-0.1.11-unsigned.hap"),
      },
    ],
    testNote: "此 HAP 已在 API 24 模拟器安装，并在首页发现在线 Windows 主机。鸿蒙实体设备尚待验证。",
    source: repository + "/tree/harmony-0.1.11/apps/harmony-client",
  },
  {
    id: "linux",
    name: "Linux",
    packages: [
      {
        id: "linux-suite",
        title: "整合版",
        role: "linux",
        description: "Ubuntu 26.04 x64。控制端内置 Rust 接收引擎，被控端首次设置需联网。",
        version: "0.1.1",
        arch: "Ubuntu 26.04 x64",
        format: "DEB",
        bytes: 42049592,
        url: published("rust-2026.11.28", "piulink-suite_0.1.1-1_amd64.deb"),
      },
      {
        id: "linux-x64",
        title: "控制端",
        role: "client",
        description: "适用于 Intel 或 AMD 64 位桌面设备。",
        version: "0.1.12",
        arch: "x64",
        format: "DEB",
        bytes: 36764216,
        url: published("unix-harmony-updates-2026.11.27", "piulink-client_0.1.12-1_amd64.deb"),
        portable: {
          format: "TAR.GZ",
          bytes: 44535978,
          url: published("unix-harmony-updates-2026.11.27", "PiuLink-Client-0.1.12-linux-x64.tar.gz"),
        },
      },
      {
        id: "linux-arm64",
        title: "控制端",
        role: "client",
        description: "适用于 ARM 64 位桌面设备。",
        version: "0.1.12",
        arch: "ARM64",
        format: "DEB",
        bytes: 33409432,
        url: published("unix-harmony-updates-2026.11.27", "piulink-client_0.1.12-1_arm64.deb"),
        portable: {
          format: "TAR.GZ",
          bytes: 42137107,
          url: published("unix-harmony-updates-2026.11.27", "PiuLink-Client-0.1.12-linux-arm64.tar.gz"),
        },
      },
      {
        id: "linux-host",
        title: "被控端",
        role: "host",
        description: "适用于 Ubuntu 26.04 x64 电脑。",
        version: "0.1.9",
        arch: "x64",
        format: "DEB",
        bytes: 3608784,
        url: published("unix-harmony-updates-2026.11.27", "piulink-host_0.1.9-1_amd64.deb"),
        portable: {
          format: "TAR.GZ",
          bytes: 4244653,
          url: published("unix-harmony-updates-2026.11.27", "PiuLink-Host-0.1.9-ubuntu26.04-x64.tar.gz"),
        },
      },
    ],
    note: "Ubuntu 26.04 x64 可用 apt 安装整合版，控制端可直接从应用菜单启动。独立控制端需另装 Moonlight Qt。Ubuntu 26.04 x64 被控端安装后，请用桌面用户运行 piulink-host-setup-user 配置运行环境。",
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
