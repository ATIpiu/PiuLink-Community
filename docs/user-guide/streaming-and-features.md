# 串流控制、进阶功能与各端设置全表

> **说明**：所有设置项、默认值与状态标签均基于 PiuLink 最新全端纯 Rust 源码（`v0.7.0 (全平台统一版本)`）逐端实证整理。  
> 状态标签：`✅ 正式支持` · `🧪 公开预览` · `⚠️ 部分支持/有限制` · `🚧 占位/未实装` · `❌ 暂不支持`

---

## 一、全端核心能力对比矩阵

| 功能维度 | Windows (`0.7.0`) | macOS (`0.7.0`) | Linux (`0.7.0`) | Android (`0.7.0`) | iOS (`0.7.0` 预览) | HarmonyOS (`0.7.0` 预览) |
| --- | --- | --- | --- | --- | --- | --- |
| **被控端 Host** | ✅ 正式支持（`PiuLinkRustStream`） | ✅ 支持（macOS 13+，纯 Rust `PiuLinkHost`） | ✅ 支持（`desktop`/`niri`/`headless`） | ❌ 纯控制端 | ❌ 纯控制端 | ❌ 纯控制端 |
| **硬件解码 / 编码** | ✅ NVENC / AMF / QSV / 软编；控制端原生 D3D11VA HEVC RExt 4:4:4（免付费 HEVC 扩展） | ✅ 纯 Rust `PiuLinkStream` VideoToolbox（H.264/HEVC/4:4:4/15+ Apple Silicon HDR）+ SVT-AV1 CPU 软编 | ✅ VA-API 硬解（需 `/dev/dri/renderD128`） | ✅ 纯 Rust NDK `AMediaCodec` 异步低延迟硬解（H.264/HEVC/AV1）+ 无锁 SPSC AAudio | ✅ VideoToolbox + 共享 Rust 引擎优先（SDR H.264/HEVC） | ✅ 系统硬解（真机待验）+ 超分/SDR→HDR |
| **虚拟屏 / 超级屏** | ✅ MttVDD（支持独占、窗口迁移、DP 唤醒恢复、10Hz 降载） | 🧪 默认构建含虚拟屏助手（最多 4 块，30–120Hz，≤4K） | ⚠️ 仅 `headless` 无头分辨率（无热插拔 UI） | ✅ 支持超级屏（平板支持「超级屏优先竖屏 1440×2160」选项，默认关闭） | ✅ 支持智能超级屏 | ✅ 支持超级屏切换 |
| **远端麦克风回传** | ✅ PiuLinkMic（WASAPI / USB-IP） | ✅ Client `PiuLinkMicrophoneCapture` → `/v1/microphone`；Host 需装 **BlackHole 2ch** | ✅ `pactl` 虚拟源（16kHz mono） | ✅ 纯 Rust AAudio 采集回传（Host/USB-IP/WASAPI） | 🧪 已实现（待真机验收） | 🧪 已实现（WASAPI / USB-IP，待真机验收） |
| **文件互传（Companion mTLS / `48012`）** | ✅ 双向 + **虚拟文件跨屏延迟拖拽**（OLE 8 MiB 滑动窗口） | ✅ 双向（单文件 2 GiB / 文件夹 16 GiB + 目录浏览下载） | ✅ 双向（Companion mTLS 上传 + 目录浏览下载） | ✅ 完整双向（纯 Rust `PIULINK1` mTLS + 系统分享 + 后台接收） | ✅ 双向（主界面与串流内上传 + 浏览主机目录下载） | ✅ 双向（主界面与串流内上传 + 浏览主机目录下载） |
| **远程终端** | ✅ 内置 `piulink-terminal-v1`（ConPTY）+ OpenSSH 密钥管理 | ⚠️ 依赖系统/SSH 管理 | ✅ Client 内置 SSH 管理 + Host 公钥审批 | ✅ 全纯 Rust 持久化终端（`piulink-terminal-v1`）+ `russh` Ed25519 SSH（已移除 JSch） | ⚠️ 仅唤起外部 `ssh://` App | ⚠️ 仅查 `/v1/ssh` 状态并复制命令 |
| **自定义多打洞服务器** | ✅ 正式支持 | ❌ 仅解析完整邀请 | ✅ 多行配置并发竞速 | ✅ `打洞服务器列表` | ❌ 无配置 UI | ❌ 硬编码双默认节点 |
| **3 态性能 HUD + 自动日志（4 MiB 上限）** | ✅ 关/简单/详细（含主机编码/客户端解码/排队/E2E） | ✅ 关/简单/详细（自动启停详细日志） | ✅ 关/简单/详细（自动启停详细日志） | ✅ 关/简单/详细（点击 HUD 或菜单循环切换） | ✅ 关/简单/详细（自动启停详细日志） | ✅ 关/简单/详细（自动启停详细日志） |
| **诊断回执与 AI 诊断体系（Bundle / QoS / MCP / Skill）** | ✅ 20 位回执 + 双端联合上传 + 离线一键诊断包（`piulink bundle`）+ 24 包真 UDP `qos-probe` + 内置 `mcp` 服务 + 导出 `piulink-diagnose-skill.zip` / `skill install` | ✅ 20 位回执 + 双端联合上传 + `--cli` 健康自检 + 统一导出 `piulink-diagnose-skill.zip` / `--cli skill install` | ⚠️ 支持 `--json diagnose` / `parse-invite` / `--headless-frames` 验收，Host 已支持响应在线联合上传 | ✅ 20 位回执 + 自动触发在线主机联合上传 | ✅ 20 位回执（含 MetricKit 崩溃栈）+ 联合上传 | ✅ 20 位回执 + 自动触发在线主机联合上传 |
| **隐私屏（隐藏被控端） / 断开锁屏** | ✅ 正式支持 | ✅ 串流栏支持隐私屏 | ✅ 串流栏支持隐私屏 / 断开锁屏 | ✅ 均支持并持久化 | ✅ 支持息屏（待真机验收） | ✅ 均支持 |
| **一次性网页端（`/piulink/web`）** | ✅ 仅 Windows Host | ❌ 不支持 | ❌ 不支持 | ❌ 不支持 | ❌ 不支持 | ❌ 不支持 |

---

## 二、Windows 端（`0.7.0`）完整设置与快捷键

统一工作台 `PiuLink.Client.Rust.exe` 点击顶部设置进入 **设置驾驶舱**，分为 **「本机被控中心」** 与 **「客户端偏好」** 两大作用域。

### A. 本机被控中心（Host）
- **顶部状态玻璃栏**：显示机器名、IP:端口及 5 种状态（`被控服务运行中` / `未检测到本机被控组件` / `未就绪（无物理屏且未装虚拟屏幕）` / **`被控服务已停止`（附带一键「启动服务」按钮）** / `正在启动被控服务`）；快捷按钮：**复制邀请 / 二维码 / 服务开启**。
- **Tab 1：概览与安全**
  - *显示与超级屏*：双屏拓扑图示、**超级屏隔离**（默认 `false`）、**静态 10Hz 降载**（默认 `false`）、默认显示器、硬件编码快捷分段（自动 / NVENC / QSV / 软件）。
  - *安全与已配对设备*：已配对设备（设为信任 / 取消信任 / 断开 / 移除）、**访问密码管理**（8–128 字符，修改前若正被远控会强制先断开）、**锁屏无感唤醒代理**（默认 `true`）。
  - *音频、网络与驱动引擎*：音频路由（自动 / 5.1 / 7.1）、ViGEmBus 状态、**P2P 直连穿透**（默认 `false`，开启前强制设密码）、**开机自启**（默认 `true`）、整包版本与检查更新。
  - *输入权限与锁屏自解*：UIPI 特权窗口拦截探测、`48011` 锁屏自动解锁就绪状态。
- **Tab 2：视频与编码**（读写 `%LOCALAPPDATA%\PiuLink\RustHost\sunshine.conf`）
  - 采集方式（自动 / `wgc` / `ddx`）、编码器（自动 / `nvenc` / `amdvce` / `quicksync` / `software`）、HEVC 模式与 AV1 模式（自动 / `0 禁用` / `1 仅通告` / `2 启用(含HDR)` / `3 强制启用`）、指定显卡适配器、指定输出显示器。
  - **NVENC 调优**：预设（P1–P7）、两遍编码（`disabled` / `quarter_res` / `full_res`）、分片编码（`driver_decides` / `enabled` / `disabled`）、HAGS 实时优先（默认 `false`）。
  - **AMD AMF 调优**：画质（`balanced` / `quality` / `speed`）、延迟模式（`ultralowlatency` / `lowlatency` / `lowlatency_high_quality`）、码率控制（`vbr_latency` / `cbr` / `cqp` / `vbr_peak`）。
  - **Intel QSV 预设**：`veryfast` / `faster` / `fast` / `medium` / `slow`。
  - **软件编码预设**：`ultrafast` / `veryfast` / `faster` / `fast` / `medium`。
- **Tab 3：显示与音频**
  - 开机自动就绪（默认 `true`）、静默驻留托盘（默认 `false`）、离线窗口自动归位（默认 `true`）、残留会话自动守护（默认 `true`）。
  - **超级隐私虚拟屏（MttVDD）**：独占虚拟屏（默认 `false`）、智能显示切换与窗口迁移（默认 `true`）；快捷操作：创建/关闭虚拟屏、一键安装 VDD（winget）、找回窗口、**修复桌面拓扑**（保存/还原物理屏分辨率与刷新率、DP 唤醒恢复）、断开当前串流。
  - **音频与外设**：启用串流音频采集（默认 `true`）、输出设备、**按进程声音屏蔽**（快捷标签 `QQ.exe` / `WeChat.exe` / `Discord.exe` / `KOOK.exe`，防止语音回声）、虚拟麦克风（PiuLinkMic · WASAPI）安装、ViGEmBus 状态。
- **Tab 4：网络与传输**
  - 局域网 IP 与 Tailscale 状态、**允许公网直连**（默认 `false`）、**启用高级自定义被控端口**（默认 `48989`，范围 `1024–65514` 且避开 `48011–48013`）、**多打洞服务器管理**。
  - 引擎传输调优：UPnP（默认 `false`）、FEC 前向纠错冗余（`1–255%`，默认 `20%`）、心跳超时（`-1` 表示默认 20 秒）。
  - **OpenSSH 远程终端与密钥管理**：启停 OpenSSH（自动同步已配对设备 Ed25519 公钥，禁用口令登录）、**网页免安装访问…**。
- **Tab 5：文件与服务**
  - `48011` / `48012` 监听状态、**自定义收件目录**（默认 `%USERPROFILE%\Downloads\PiuLink`）、发送文件、语言（默认 `system`）、重启串流引擎、打开日志、**导出诊断 Skill（`piulink-diagnose-skill.zip`）**、上传诊断日志。

### B. 客户端偏好（Client）
- **Tab 1：画面与连接**（支持串流中热改后点击 **「应用并重连」**）
  - *画面与码率*：目标显示器、分辨率（默认 `1920x1080`）、帧率（默认 `60 FPS`）、码率滑块（`5000–120000 Kbps`，默认 `35000 Kbps`）、自动码率（默认 `true` / `balanced`，可选 均衡 / 稳定 / 画质 / 固定）、编码（默认 `auto`）、隐私屏（仅本次运行内存态）、HDR（默认 `false`）、**4:4:4 色度采样**（默认 `false`，原生 D3D11VA HEVC RExt 硬解）、色彩范围（默认 `auto` / 受限 / 完整）、远程显示缩放（默认 `0` 沿用主机，可选 `100%–500%`）、内容自适应编码（默认 `false`）、丢包保画质（默认 `false`）、串流自动归集窗口（默认 `false`）。
  - *音频与输入*：窗口模式（默认 `fullscreen` / 窗口 / 无边框全屏）、声道（默认 `stereo` / 5.1 / 7.1）、VSync（默认 `false`）、Frame Pacing（默认 `false`）、两端同时播音（默认 `false`）、失焦静音（默认 `false`）、桌面绝对鼠标（默认 `true`）、捕获系统快捷键（默认 `fullscreen` / 从不 / 始终）、麦克风方式（自动 / WASAPI / USB-IP）、按需自动开麦（默认 `false`）、模拟手柄（沿用主机 / 自动 / Xbox 360 / DualShock 4 / DualSense USB-IP，支持 XInput 震动）、多手柄（默认 `true`）、后台响应手柄（默认 `false`）、交换 AB/XY（默认 `false`）、摇杆死区（默认 `7%`）、虚拟手柄（默认 `false`）、性能浮层（默认 `true`）。
  - *办公与剪贴板*：文本剪贴板同步（默认 `true`，4 层防回环）、**剪贴板隐私保护**（默认 `true`，忽略密码管理器敏感内容）、**虚拟文件跨屏延迟拖拽**（默认 `true`）。
  - *高级网络*：自定义连接与扫描端口（默认 `48989`）、多打洞服务器配置。
- **其余 Tab**：`外观体验`（浅色/深色/跟随系统、透明效果、减少动效）、`日志与诊断`（JSONL 日志 7 天/64 MiB 轮转、导出便携式 `piulink-diagnose-skill.zip`、上传脱敏摘要拿 20 位回执；命令行同步提供 `piulink bundle` 离线一键聚合包、`piulink qos-probe` 24 包真 STUN UDP 丢包抖动探测与内置 `piulink mcp` / `piulink-host mcp` 零配置 AI 接入）、`版本与更新`、`社区与反馈`。

### C. Windows 串流内完整快捷键与悬浮条
全部快捷键前缀为 **`Ctrl + Alt + Shift + <键>`**（以播放器实际绑定为准）：

| 快捷键 | 功能 | 快捷键 | 功能 |
| --- | --- | --- | --- |
| `Q` | 断开并退出串流 | `P` | 开关小窗画中画（PiP） |
| `X` | 切换全屏 / 窗口 | `W` | 开关仅观看模式 |
| `M` | 切换鼠标模式（绝对 ↔ 相对） | `C` | 切换本地/远端光标（绝对鼠标下） |
| `L` | 锁定 / 释放鼠标指针区域 | `V` | 将本地剪贴板文本键入远端 |
| `S` | 开关性能 HUD | `D` | 最小化串流窗口 |
| `1`–`9` | 无中断热切换至第 1–9 块远端屏幕 | `O` | 打开串流控制面板 |

> **多屏一体化 Tab 栏**：当远端被控主机屏幕数 ≥ 2 时，Windows 自定义标题栏自动展开 Windows Terminal 风格相连多屏叶签，全屏顶部悬浮控制舱内嵌 UU 远程风格多屏分段胶囊，支持点击或 `Ctrl + Alt + Shift + 1..9` 一键秒切；单屏时自动隐藏。
> 注：旧版本界面提示文案曾误写 `Z 释放鼠标`，播放器源码实际绑定为 **`L`** 与 **`M`**。

**串流悬浮条菜单**：`屏幕`（分辨率/帧率/切屏/刷新/隐私屏（隐藏被控端）/全屏/最小化/小窗）、`输入`（观看模式/本地光标/完整按键透传/发送 `Ctrl+Alt+Del`）、`连接`（码率/性能数据）、`会话`（静音/麦克风/断开后锁定主机/退出串流）。

---

## 三、macOS 端（`0.7.0` 纯 Rust）设置与边界

- **纯 Rust 架构**：主壳 `piulink-mac`（Cocoa + WKWebView）、播放器 `PiuLinkStream`（VideoToolbox + CoreAudio + Cocoa）、主机 `PiuLinkHost`（ScreenCaptureKit + VideoToolbox + SVT-AV1 + CoreAudio）、隧道 `piulink-direct`，零 `.NET / Avalonia / Qt / FFmpeg` 依赖。
- **控制端**：外观（默认 `light` 浅色、雾面玻璃 `true`、减少动效 `false`）；单主机偏好支持自定义分辨率与 **`match_client` 自适应客户端分辨率**、自动码率（`balanced`）、全屏、VSync、编码 `auto`、**3 态性能 HUD（关 / 简单 / 详细）**、**macOS 剪贴板默认关闭（需显式开启）**、手柄死区 `7%`；当被控主机拥有多块屏幕（`>= 2`）时，窗口顶沿与全屏顶部悬浮舱自动呈现 **原生毛玻璃多屏 Tab 栏**（支持点击秒切与 `Ctrl + Option + Shift + 1..9` 快捷键，单屏自动退化为极简细把手）；串流控制栏内置快捷组合键、隐私屏（隐藏被控端）、Companion mTLS 双向文件传输与 `PiuLinkMicrophoneCapture` 麦克风回传。
- **被控端（macOS 13+）**：登录后打开 PiuLink（默认 `false`）、启动时开启主机（默认 `false`）、会话守护（默认 `true`）、端口 `48989`（范围 `1029–65514`）、外部 P2P（默认 `false`，强制 `48989` 且需访问密码，邀请有效 **2 分钟**）、允许客户端共享纯文本剪贴板（默认 `false`）、麦克风回传（默认 `false`，依赖 **BlackHole 2ch**）、虚拟屏幕助手（默认直接分发构建内置，最多 4 块 30–120Hz ≤4K）、支持 `POST /v1/diagnostics/upload` 双端联合日志上传、与 Windows 统一支持导出便携式 **`piulink-diagnose-skill.zip`** 及 `piulink-mac --cli doctor/check/logs/port/skill` 命令行自检。

---

## 四、Linux 端（`0.7.0`）设置与边界

- **控制端（GTK3 + WebKit2GTK，播放器需 X11/XWayland）**：默认 `1920×1080` / `60 FPS` / `20000 Kbps`、编码 `auto`、声道 `stereo`、帧节奏 `balanced`、HDR `false`（禁与 H.264 同开）；支持多行打洞服务器并发竞速、多窗口串流、SSH 终端管理；当被控主机拥有多块屏幕（`>= 2`）时，播放器窗口顶部自动启用 **`36 px` 零遮挡停靠式多屏 Tab 栏**（全屏顶部悬浮舱同步提供多屏分段胶囊，支持点击秒切与 `Ctrl + Alt + Shift + 1..9` 快捷键）；已接入 Companion mTLS **双向文件传输（上传 + 远程目录浏览下载）** 与 **串流内会话控制栏**（隐私屏、断开锁屏、快捷组合键与自定义快捷键、码率/静音/仅观看/全屏/文件传输入口）。剪贴板需 `wl-clipboard` / `xclip` / `xsel`。
- **被控端（`piulink-linux-host`）**：会话模式 `desktop`（默认）| `niri` | `headless`（默认 `1920×1080`，`≤32MP`）；端口 `48989`（`1024–65514`）；`access-password`（已弃用 4 位 PIN）；`public-direct`（默认 `false`）；虚拟手柄 `auto` / `xone` / `ds5` / `switch` / `off`；虚拟麦克风默认关（`pactl` 16kHz mono）；`loginctl` 自动解锁与 `systemd-inhibit` 防休眠；OpenSSH 公钥审批。

---

## 五、移动端与 TV 端设置亮点

### 1. Android / Android TV（`0.7.0` ✅ 纯 Rust 正式支持）
- **纯 Rust 核心升级**：移除全部 32.24 MiB 遗留 C `jni/` 与 OkHttp/JSch/BouncyCastle/JmDNS/JCodec 依赖，所有协议、加密、文件传输、终端（`russh` + `piulink-terminal-v1`）、麦克风与输入状态机均由 Rust `libmoonlight-core.so` 处理；音频改用 **AAudio 无锁 SPSC 环形缓冲回调**（平滑淡出防断续），视频采用 **NDK `AMediaCodec` 独立异步排空低延迟硬解**，`arm64-v8a` APK 体积压缩至 ~`5.93 MiB`。
- **8 大设置分组**：`帧率与码率`（默认 `1920×1080` / `60 FPS` / 自动码率 `balanced` / 丢包保画质 `true` / 帧同步默认 `latency` / 码率 `0.5–150 Mbps`；**显示器、分辨率与帧率已统一收敛到串流内「屏幕设置」并按电脑分别记忆**，`0.3.413+` 已移除旧版「解锁所有可用帧数」开关）、`触控与双指手势`（默认触控板 `1×`、原生 10 点多点触控、虚拟右摇杆控鼠标视角、侧边/底部快捷栏、外接键盘 Esc 透传、键盘拦截无障碍）、`音频`、`实体手柄`（X360/DS4/DS5 USB-IP、陀螺仪、设备震动回退、USB 驱动）、`虚拟手柄`（含自定义虚拟按键层 `virtualkeys`）、`外观与画中画`（PiP、后台保活默认 15 分钟、P2P 后台保活）、`主机与网络`（麦克风后端、**自定义打洞服务器列表**、锁屏自动解锁、SOPS）、`编码、HDR 与超级屏幕`（编码/HDR/完整色彩/性能浮层/检查更新/查看日志与诊断回执上传）。
- **平板超级屏竖屏偏好**：在 Android 平板上可到「设置 → 画面」打开「超级屏优先竖屏（1440 × 2160）」（默认关闭），再启动超级屏。Windows Host 提供 1440 × 2160、60 Hz 档位时客户端优先选用，没有该档位时沿用可用分辨率（仅旋转平板不会给电脑增加显示模式）。串流中切换超级屏若当前解码器无法切换到竖屏高度，按提示确认重连即可；关闭竖屏偏好后下次进入超级屏按原有设置选档。
- **Windows 独占超级屏恢复提示**：独占期间实体屏会暂时熄灭，退出串流后请等几秒让 Windows 重新识别显示器再检查主屏、位置、刷新率与缩放；网络中断自动重连时实体屏可能短暂亮起后再次熄灭。

### 2. iOS / iPadOS（🧪 公开预览）
- Matte 扁平设置页 + 原生完整设置页（默认优先共享 Rust 接收引擎）；支持智能超级屏、后台 PiP、隐私屏（隐藏被控端）、**自由悬浮自定义屏幕按钮（含多指同时与 3D 视角滑动）**、**可收起/拖动底部快捷栏 + 粘滞修饰键 + 自定义快捷键**、**虚拟手柄位置编辑与安全区避让**、**触控手势优化（触控板三指平移 / 直触双指滚轮）与「触控手势说明」**、**主界面与串流内双向文件传输（上传 + 浏览电脑目录下载）**、悬浮按钮闲置半透明/隐藏、屏幕方向快切、MetricKit 诊断回执上传。
- **当前预览版已知限制**：Matte 扁平设置页内 `240 FPS` 选项实际被钳制为 `30/60/90/120`；`Esc 透传` 与 `声道` 开关在扁平页暂未落盘，请在**原生设置页**修改。

### 3. HarmonyOS（🧪 公开预览）
- 13 个完整折叠分组（横屏双栏导航）：默认 `1080p` / `60 FPS` / `20 Mbps`、HDR10/HLG + 后处理超分/SDR→HDR、直触默认（三指呼出输入法）、DS5（USB/IP）、**虚拟麦克风支持 WASAPI 与 USB/IP 双后端**、隐私屏（隐藏被控端）、断开锁屏、**可收起/拖动底部快捷栏 + 粘滞修饰键 + 自定义快捷键**、**虚拟手柄安全区/底栏避让与拖拽编辑**、**主界面与串流内双向文件传输（上传 + 浏览电脑目录下载）**、触控手势说明、屏幕方向快切、悬浮按钮闲置半透明/隐藏、诊断日志回执上传、设置备份恢复。
- **当前预览版已知限制**：实体真机硬解/HDR/实体手柄待真机验收；终端页仅查 `/v1/ssh` 状态并复制命令。

## 六、全端对齐：自定义屏幕按钮/快捷键、虚拟手柄定位、双向文件传输与麦克风修复

- **自定义屏幕按钮与底部快捷栏（Android / iOS / iPadOS / HarmonyOS）**：
  - 底部快捷栏支持点击 `⌄` 收起为底部小药丸、按住 `↕` 上下拖动位置、点亮 `Ctrl/Alt/Shift/Win` 粘滞组合键芯片，以及 `+` 添加自定义快捷键（长按删除）。
  - iOS / iPadOS 新增自由悬浮**自定义屏幕按钮**（`PLCustomButtons`），支持添加单键或组合键、编辑模式自由拖拽/调大小/透明度，且支持与 WASD 和 3D 视角滑动同时多指操作。
  - 左右悬浮按钮支持**「悬浮按钮闲置半透明」**与一键隐藏；串流菜单「画面」页支持**「屏幕方向」**快切（自动旋转 / 横屏 / 竖屏）。
- **虚拟手柄位置优化与编辑（Android / iOS / iPadOS / HarmonyOS）**：
  - 修复默认手柄布局未避让底部快捷栏、刘海/灵动岛安全区以及竖屏/平板宽屏比例导致的重叠或偏移问题（含 Android `GUIDE` 键居中修正与拖出边界钳制）。
  - 串流菜单「输入」页均新增 **「编辑手柄位置」** 与 **「重置手柄位置」**，支持自由拖拽、缩放/透明度调节与按方向持久化。
- **触控手势说明（Android / iOS / iPadOS / HarmonyOS）**：
  - 串流菜单「输入」页与设置页均可随时打开 **「触控手势说明」**；触控板模式放大后支持三指平移画布，直接点击模式未放大时支持双指上下/左右滚轮。
- **全 6 端双向文件传输与快捷组合键（Android / iOS / HarmonyOS / Windows / Linux / macOS）**：
  - 所有 6 端均已接通 Companion mTLS 双向文件传输（`GET /v1/transfer/roots`、`POST /v1/transfer/list`、`POST /v1/transfer/download` + 上传），在主界面与串流内菜单均可直接上传文件或浏览电脑目录并下载，无需退出串流。
  - Windows / Linux / macOS 桌面控制端串流栏/控制面板均新增 **「快捷组合键」**（内置 `Ctrl+Alt+Del`、`Win+L`、`Alt+Tab`、`Ctrl+Shift+Esc`、`Win+D` + 可持久化自定义快捷键）并统一 **「隐私屏（隐藏被控端）」** 文案。
- **麦克风全链路优化**：
  - Windows Host 打开虚拟麦克风时自动解除静音并保底音量，退出时恢复，修复 `usbip` 探测缓存锁死与 `Connection: keep-alive, Upgrade` 头兼容。
  - Windows 控制端修复无 display lease 时误回退至不支持的 UDP 通道（改为自动生成 UUID 直连 `/v1/microphone`），且 `eCommunications` 静音时自动回退至 `eConsole` / `eMultimedia`。
  - Android 修复缺 `EXTRA_DISPLAY_PREPARATION` 时按钮不可用、延长首次 ACK 超时至 12s 并支持 `VOICE_COMMUNICATION` → `MIC` 自动回退；HarmonyOS 改为同时支持 `wasapi` 与 `usbip`；iOS 修复菜单页弹出时触发中断；macOS 接通 `PiuLinkMicrophoneCapture` 到 `/v1/microphone`。
- **全 6 端统一 3 态性能 HUD、双端联合日志上传、离线一键诊断包与内置 MCP / Skill 体系**：
  - 全 6 端统一 `关闭 → 简单 → 详细 → 关闭` 3 态 HUD：详细模式展示主机编码耗时、客户端解码耗时、排队/渲染耗时、端到端估算延迟、RTT/抖动与丢帧率，并自动每秒记录诊断日志；切离详细模式或退出串流立即停写，全局日志文件固定上限 **4 MiB** 自动滚动覆盖。
  - 客户端上传诊断日志时，若被控主机在线且已配对，自动经 `48011` mTLS 调用 `POST /v1/diagnostics/upload` 触发双端联合上传（共享同一 `correlationId`）；无头 Windows 主机亦可单独运行 `piulink-host upload-logs --dry-run --json` → `--yes` 两阶段上传。
  - Windows 控制端提供离线一键聚合诊断包（`piulink bundle --with-local-host --json`）与 24 包真 STUN UDP 丢包/抖动探测（`piulink qos-probe --json`）；Windows 与 macOS 统一支持导出便携式 **`piulink-diagnose-skill.zip`** 及 CLI 一键安装（`skill install` across `claude|codex|cursor|gemini|agents|all`），同时 `piulink mcp` 与 `piulink-host mcp` 提供零依赖内置 `stdio` MCP 服务供 Claude Code / Codex / Cursor / Gemini CLI 即插即用。
  - 全平台支持 `match_client` 自适应客户端分辨率模式，并修复设备与路由重命名同步。
