export const repository = "https://github.com/ATIpiu/PiuLink-Community";
export const edition = {
  date: "2026-12-31",
  displayDate: "2026.12.31",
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
        version: "0.8.5",
        arch: "x64",
        format: "EXE",
        bytes: 20762285,
        sha256: "5c262eb579363b8fb5cc6c4a93af9783d93d9401c3a4b027658abf6033614911",
        url: published("v0.8.5", "PiuLink-v0.8.5-win-x64.exe"),
      },
      {
        id: "win-assist",
        title: "远程诊断助手",
        role: "assist",
        description: "独立临时远程排障工具（纯 Rust Native P2P · TLS 1.3 · 零驻留 · 最长 5 小时）。支持填写问题描述并实时同步，关闭窗口即销毁，不安装后台服务。",
        version: "0.2.1",
        arch: "x64",
        format: "EXE",
        bytes: 3404800,
        sha256: "04f0d15610abfca2643c1152a75cc296df1823292f31ef0953d159a172841eb7",
        url: published("assist-0.2.1", "PiuLink-RemoteAssist-0.2.1-win-x64.exe"),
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
        version: "0.8.5",
        arch: "通用",
        format: "APK",
        bytes: 17088913,
        sha256: "bb52a1e98dc08f237002245add5794ebffdf53cdc17ad79667bb0f753c4957cb",
        url: published("v0.8.5", "PiuLink-v0.8.5-android-universal.apk"),
      },
      {
        id: "android-arm64",
        title: "ARM64 精简版",
        role: "mobile",
        description: "仅含 arm64-v8a，适合 64 位 ARM 设备。与通用版提供相同的串流快捷键。",
        version: "0.8.5",
        arch: "ARM64",
        format: "APK",
        bytes: 6274084,
        sha256: "020998e2c302131c625c3f227cae7ec6f1ceece118a548a1a62fdfa3039d09d1",
        url: published("v0.8.5", "PiuLink-v0.8.5-android-arm64-v8a.apk"),
      },
    ],
  },
  {
    id: "macos",
    name: "macOS",
    packages: [
      {
        id: "mac-arm64", title: "Apple Silicon 整合版", role: "client",
        description: "100% 纯 Rust 架构（主被控一体），内置 VideoToolbox 原生硬解播放器与直连工具（9.01 MiB）。",
        version: "0.8.5", arch: "ARM64", format: "ZIP", bytes: 9449601,
        sha256: "871e575e8f5ceabb736dde68a5e103b0bd7e4686ccf694633b13730b9e7cd673",
        url: published("v0.8.5", "PiuLink-v0.8.5-macos-arm64-unsigned.zip"),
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
    source: repository + "/tree/v0.8.5/apps/macos-client",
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
        version: "0.8.5",
        arch: "ARM64",
        format: "IPA",
        bytes: 7132206,
        sha256: "1ad7639b3c70f193533875c3efcd2dbd329de6f4d9a266523ccc60a402e08711",
        url: published("v0.8.5", "PiuLink-v0.8.5-ios-arm64-unsigned.ipa"),
      },
    ],
    testNote: "iPhone 模拟器已验证桌面画面、声音和键鼠输入。实体 iPhone 和 iPad 尚未实测。",
    note: "支持 IP 直连和主机授权。VoiceOver 可读出带封面的应用名称。",
    source: repository + "/tree/v0.8.5/apps/ios-client",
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
        description: "纯 Rust 统一整合端（x64，4.01 MiB）。单包内置控制端 GUI、串流播放器、被控端与 P2P 隧道，零 .NET / Qt 依赖。",
        version: "0.8.5",
        arch: "x64",
        format: "DEB",
        bytes: 4204088,
        sha256: "06fee7e142474b6c48ceda08620a13a7bae041ad9cf563f680eeccd0f4b5cff5",
        url: published("v0.8.5", "PiuLink-v0.8.5-linux-amd64.deb"),
      },
      {
        id: "linux-assist",
        title: "远程诊断助手",
        role: "assist",
        description: "独立临时远程排障工具（静态编译免依赖 · TLS 1.3 · 零驻留）。推荐直接终端执行一行命令：`curl -fsSL https://blog.atipiu.org/piulink/assist.sh | sh`（需排查系统服务时改用 `| sudo sh`），按 Ctrl+C 退出即清理。",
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
