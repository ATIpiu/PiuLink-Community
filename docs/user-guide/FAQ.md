# 常见问题解答（FAQ）

### 1. PiuLink 用到哪些端口？会和 Sunshine 冲突吗？
默认基础 HTTP 端口为 **`48989`**（HTTPS `48984`、管理回环 `48990`、Video UDP `48998`、Control UDP `48999`、Audio UDP `49000`、RTSP `49010`），固定伴随通道为 **`48011`**（TCP mTLS，授权与终端）、文件传输 **`48012`**（TCP mTLS）。  
Windows 纯 Rust 整合版（`0.2.332`）使用独立服务名 `PiuLinkRustStream` 与 `48989` 端口，**默认已与独立 Sunshine（`47989`）共存，不再冲突**。

### 2. 怎么修改默认端口？
- **Windows**：在 **「本机被控中心 → 网络与传输 → 启用高级自定义被控端口」** 可视化修改（范围 `1024–65514`，自动校验避开 `48011–48013`）；或命令行运行 `piulink-host.exe set-port <新端口>`。
- **macOS**：停止主机后在设置修改「串流端口」（范围 `1029–65514`），或运行 `/Applications/PiuLink.app/Contents/MacOS/piulink-mac --set-port <新端口>`。
- **Linux**：运行 `piulink-linux-host set-port <新端口>`（范围 `1024–65514`）。

### 3. 手机、平板、电视能当被控端吗？
**不能。** 仅 **Windows / macOS / Linux 桌面端**是控制端 + 被控端一体化应用；**Android / iOS / HarmonyOS 移动端均为纯控制端**。

### 4. PiuLink 还需要注册账号吗？数据会经过服务器吗？
不需要注册账号。画面、键鼠手柄输入和文件全程走**点对点（P2P）加密直传**；官方信令服务器仅在 P2P 握手期间提供内存态寻址，不中转音视频与文件流量。

### 5. 目前有官方公网中继服务器吗？双层 NAT 打不通怎么办？
目前生产链路使用 `ice`/`punch` + QUIC 直连，**尚未上线公网流量中继**。若双方均处于双层对称型 NAT 下无法直连，建议：
- 检查是否双方具备可用 IPv6；
- 搭配 Tailscale / WireGuard / EasyTier 等组网工具后直接使用对方虚拟 IP 连接；
- 在 Windows / Linux / Android 端配置多个自定义打洞服务器并发竞速。

### 6. 为什么升级到新版后没有 4 位 PIN 了？
为了提高公网与局域网安全性，旧 4 位 PIN 已全面停用，统一升级为 **8–128 字符访问密码（PBKDF2 哈希）+ `48011` mTLS 设备证书授权**。输对密码或点击「允许本次」默认仅当次有效，永久信任需在被控端「安全与已配对设备」中手动开启。

### 7. 网页免安装端（`/piulink/web`）能打游戏、传文件吗？
不能。网页端仅限 **Windows Host** 发起，单次有效 **10 分钟**，采用 GDI 截屏 + JPEG 分片走 WebRTC DataChannel（仅 STUN 无 TURN），定位是**应急免安装控制或远程演示（`.present`）**；不支持硬解低延迟游戏、手柄、多屏切换、文件互传和远程终端。

### 8. Windows 客户端一定要装 WebView2 吗？
是的。Windows 控制端图形界面（Matte UI / Dioxus Desktop）仍依赖 **Microsoft Edge WebView2 Runtime**（缺失时会提示自动下载或可离线安装）；被控端守护进程/服务与两端 CLI **不依赖 WebView2**。

### 9. macOS、iOS、HarmonyOS 是正式版还是预览版？
- **macOS (`0.1.50`)**：纯 Rust 整合版未签名 ZIP（零 .NET / Qt 依赖），包含控制端（`piulink-mac` + `PiuLinkStream`）与被控端（`PiuLinkHost`），默认包含虚拟屏幕助手；虚拟 HID 手柄受 Apple 签名授权限制。
- **iOS (`0.1.29`)** / **HarmonyOS (`0.1.31`)**：均为**公开预览未签名包**（需自行签名），实体真机全量验收仍在进行中，详见 **[串流控制与各端设置全表](streaming-and-features.md)** 中的限制说明。

### 10. 串流卡顿、高延迟或声音断续怎么快速定位？开启详细 HUD 日志会占满存储吗？
- 在串流中点击 **HUD** 切换到 **「高级 / 详细 HUD」**，界面会实时展示**主机编码耗时、客户端解码耗时、排队/渲染耗时、端到端估算延迟、RTT 抖动与丢帧率**，并自动开始每秒记录详细串流日志；直接截图或点击 **「上传诊断日志」**（客户端与主机在线时自动触发双端联合上传）把 20 位回执号发给客服即可快速定位。
- **不会占满存储**：切回「简单 HUD」、关闭 HUD 或退出串流后立即停止记录，且全局日志严格限制在 **4 MiB** 上限内自动覆盖最旧记录。

### 11. PiuLink 的开源许可是怎样的？
PiuLink 自有组件采用 **PolyForm Noncommercial 1.0.0**（非商业开源许可），集成的第三方串流引擎与派生组件遵循 **GPLv3** 协议，详见主仓库 `LICENSE.md`。
