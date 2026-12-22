# 故障排查与自助诊断

## 一、高频问题速查表

| 现象 / 错误提示 | 常见原因 | 排查与解决步骤 |
| --- | --- | --- |
| **本机被控中心提示「被控服务已停止」** | Windows 服务 `PiuLinkRustStream` 未运行 | 在首页 → **「本机被控中心」** 顶部状态栏直接点击一键 **「启动服务」** 按钮（`0.2.331+` 新增）。 |
| **连接失败 / 防火墙拦截** | 第三方安全软件（火绒 / 360 / 腾讯电脑管家 / 卡巴斯基等）拦截 | 检查诊断码：`FIREWALL_BLOCKED` / `FIREWALL_THIRD_PARTY_CONTROLLED` / `FIREWALL_MISSING_ENGINE` / `FIREWALL_MISSING_48011`。在对应安全软件中放行 TCP `48989`、`48011`、`48012` 与 UDP `48998–49000` 及 `piulink-stream-host.exe`。 |
| **等待播放器显示远端首帧超时** | 采集/编码失败、被控端无可用显示器或 GPU 驱动异常 | 核查是否显示 `DISPLAY_NOT_READY`（无物理屏且未装 MttVDD 虚拟屏）；尝试在 **「本机被控中心 → 视频与编码」** 将采集切到 `wgc`/`ddx` 或编码切到 `software` 复测。 |
| **TLS 证书不符 / 无法配对** | 重装被控端或残留旧配对凭证 | 在控制端设备菜单/连接失败弹窗点击 **「清除旧授权并重连」**，重新输入访问密码授权。 |
| **公网 P2P 邀请过期或打洞失败** | 系统时间偏差、虚拟网卡抢占、未设密码、双层对称 NAT | `0.2.329+` 双端（Host 与全平台控制端）均已启用**服务器 `Date` 时钟锚定与 HTTP 400 自动纠偏重试**，并在全平台过滤 VPN/容器/虚拟交换机优先走默认网关有线物理网卡；若双方均为双层对称 NAT，当前暂无公网中继，请开启 IPv6 或配合组网工具直连。 |
| **与本机独立 Sunshine 冲突** | 旧版迁移残留或手动改成了 `47989` | 纯 Rust 整合版（`0.2.329`）已改用独立服务名 **`PiuLinkRustStream`** 与默认端口 **`48989`**，默认与独立 Sunshine 共存；若仍冲突，在 **「本机被控中心 → 网络与传输」** 检查端口是否被设为 `47989`。 |
| **`os error 997`（`WSA_IO_PENDING`）** | 旧版 Windows UDP 异步 I/O 报错 | `0.2.318+` 已在 ENet 层将 `996/997/10035` 等纳入瞬态容错，升级到 `0.2.331` 即可消除。 |
| **Windows 客户端启动缺少 WebView2** | 系统精简版缺少 Edge WebView2 Runtime | 联网自动安装或手动下载微软 Evergreen WebView2 离线包安装（Host 与 CLI 不依赖 WebView2）。 |
| **Windows 安装报错 `0x80070643`** | 残留旧 MSI 状态或权限不足 | 以管理员身份重跑整合包；或使用官方清理脚本 `apps/windows-suite/PiuLink-Cleanup.ps1` 后重装。 |
| **Linux 播放器无法启动** | 纯 Wayland 无 XWayland | `piulink-linux-player` 当前依赖 **X11/XWayland**；请确认会话已启用 XWayland 或切换至 X11 会话。 |
| **macOS 升级后无法控屏或控键鼠** | 未签名 ZIP 升级后 TCC 权限不继承 | 在「系统设置 → 隐私与安全性」重新勾选 `PiuLink` 的「录屏与系统录音」与「辅助功能」。 |
| **画面卡顿、掉帧、高延迟或声音断续** | 主机编码过载、解码器降频、Wi-Fi 抖动或音频欠载 | 在串流中点击 **HUD** 切换至 **「高级 HUD」**（显示主机编码耗时、客户端解码耗时、排队耗时、RTT 抖动、丢帧率并自动记录详细串流日志），**直接截图高级 HUD** 或点击 **「上传诊断日志」**（支持双端联合自动上传）发给客服/开发者定位。 |

---

## 一点五、性能浮层（HUD）分级与自动日志规则（全 6 端统一）

PiuLink 全 6 端（Windows / macOS / Linux / Android / iOS / HarmonyOS）统一支持 **3 态 HUD 循环切换（关闭 → 简单 → 高级 → 关闭）**：

1. **简单 HUD**：仅显示紧凑的关键指标（分辨率@FPS · 码率 · RTT · 丢帧率），**不记录串流详细日志**。
2. **高级 HUD**：完整显示视频编解码器、解码/音频后端、接收/解码/渲染 FPS、实际/目标码率、**主机编码耗时**、**客户端解码耗时**、**排队/绘制耗时**、RTT/抖动与端到端估算延迟；**开启高级 HUD 期间自动每秒记录详细串流日志**。
3. **自动停止与固定空间上限**：关闭高级 HUD、切回简单 HUD 或退出串流时**立即停止记录**；全局日志文件严格限制在固定大小（**4 MiB**）内，超出后自动按行覆盖最旧日志，不会无限膨胀占用存储空间。

---

## 二、一键上传 20 位诊断回执（支持双端自动联合上传）

遇到卡顿、断流或难以复现的问题时，可在控制端点击上传脱敏诊断日志（服务端保留 14 天、上限 2048 份，接口 `POST /piulink/v1/diagnostics`，自动脱敏并返回 **20 位十六进制回执号**）。

- **双端自动联合上传（全 6 端 + 主机端支持）**：当客户端与被控端主机**同时在线且可通信**时，客户端上传日志后会自动通过配对加密通道向主机发送轻量联合信号（`POST /v1/diagnostics/upload`），携带同一关联编号触发主机同步上传本机诊断日志；你只需把这 **1 个 20 位回执号**（以及可选的高级 HUD 截图）发给客服即可同时排查双端日志。
- 若被控端当时离线或无法直连，也可以在被控端单独点击上传，并将两端回执号一并提供。

| 平台 | 上传入口路径 |
| --- | --- |
| **Windows** | **「客户端偏好 → 日志与诊断 → 上传脱敏诊断摘要」** 或 **「本机被控中心 → 文件与服务 → 上传诊断日志」**（也可在此导出 `piulink-diagnose-skill.zip`） |
| **macOS** | 应用内设置 / 诊断页上传脱敏摘要（也可导出 AI 诊断 Skill） |
| **Android** | **「设置 → 编码、HDR 与超级屏幕 → 查看日志」**（支持上传脱敏诊断摘要） |
| **iOS** | Matte 设置页底部 **「查看与上传诊断日志」**（含 MetricKit 崩溃诊断） |
| **HarmonyOS** | **「设置 → 关于 / 性能与调试 → 诊断日志上传」** |
| **Linux** | 暂不支持一键上传回执；请复制诊断 JSON 或运行下方 `piulink-linux diagnose` |

---

## 三、按真实源码校准的各端 CLI 自检命令

> ⚠️ **纠偏说明**：旧版文档提到的 `piulink-host.exe displays --json`、`audio --json`、`tunnel --json` 仅存在于历史 C# 版，**纯 Rust 版 `piulink-host.exe` 中不存在这三个子命令**。请以以下真实命令为准：

### 1. Windows 被控端 CLI（`piulink-host.exe`）
支持子命令：`doctor`、`check`、`status`、`port`、`set-port`、`end-stream`、`repair-desktop`、`probe`、`terminal-helper`、`terminal-attach`。
```powershell
piulink-host.exe doctor
piulink-host.exe status
piulink-host.exe port
piulink-host.exe set-port 48989
piulink-host.exe repair-desktop
```

### 2. Windows 控制端 CLI（`piulink.exe`）
真实支持 16 个子命令，包含：`status`、`tunnel`、`stream-stats`、`logs`、`version`、`skill <show|status|install>` 等，以及 `stream --auto-bitrate`。
```powershell
piulink.exe status
piulink.exe tunnel
piulink.exe stream-stats
piulink.exe logs
piulink.exe skill status
```

### 3. macOS 内置 CLI（`piulink-mac`）
```bash
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --check --json
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --ports
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --set-port 48989
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --probe-host <IP>
```

### 4. Linux CLI（`piulink-linux` & `piulink-linux-host`）
```bash
piulink-linux diagnose
piulink-linux probe
piulink-linux displays
piulink-linux local-host status
piulink-linux-host access-password status
piulink-linux-host set-port 48989
```

---

## 附录：远程诊断助手（Windows / macOS / Linux · P2P 打洞失败远程协助教程）
如遇复杂网络、P2P 打洞失败、显卡编码或显示恢复故障需要群主远程协助排查，请前往官网下载中心（`https://blog.atipiu.org/piulink/#downloads`），在**控制端与被控端**都下载安装 **PiuLink 远程诊断助手**（`TLS 1.3 · 零驻留`，退出即销毁，不安装后台服务）：

- **Windows x64**（`PiuLink-RemoteAssist-0.1.0-win-x64.exe`）：
  1. 下载后**右键选择「以管理员身份运行」**。
  2. 设置一个**临时密码**，将连接信息与临时密码**私聊发给群主**（请勿发在公开群聊）。
  3. 远程调试结束后，**立即将密码修改回自己的密码**，并在「本机被控中心 → 概览与安全 → 安全与已配对设备」中**清理调试期间新增的信任设备**。
- **macOS（Apple Silicon / Intel 通用）**（`PiuLink-RemoteAssist-0.1.0-macos-universal.zip`）：
  1. 解压后将 `PiuLink-RemoteAssist.app` 拖入「应用程序」并打开；若提示未签名拦截，前往 **「系统设置 → 隐私与安全性」** 点击 **「仍要打开」**。
  2. 按提示授予必需权限（**「录屏与系统录音」「辅助功能」「本地网络」**）。
  3. 同样设置一个**临时密码**，连同连接信息**私聊发给群主**协助调试。
  4. 调试结束后，**立即将密码改回自己的密码**，并在「安全与已配对设备」中**移除调试期间新增的信任设备**。
- **Linux x64（静态编译免依赖）**（`PiuLink-RemoteAssist-0.1.0-linux-x64.tar.gz`）：解压后在终端运行 `./PiuLink-RemoteAssist`，按 `Ctrl+C` 退出即清理。

普通日常使用请直接使用官网各平台统一主安装包。
