# 故障排查与自助诊断

## 一、高频问题速查表

**设备列表里有好几台与本机同名的电脑，怎么区分？**

P2P 卡片上的 `127.x.x.x` 地址是隧道在本机的临时入口。隧道关闭后，这个地址可能由本机服务响应。旧版本曾把本机名称写到远端卡片上。Windows 从 v0.8.8 开始会核对主机身份。旧 P2P 卡片与本机同名且没有手动命名时，会显示形如“P2P 设备 · A1B2C3”的短标签。

请先核对要连接的主机，连通后可以给卡片设置便于辨认的名称。短标签用于区分列表条目，身份确认以配对信息为准。遇到主机身份变化提示时，请联系对方核实设备再继续。

**连接 Linux 后看到整张拼接桌面，或切屏时一直显示“正在同步远端屏幕列表”，怎么办？**

先在被控电脑的系统显示设置中确认两块屏幕已启用扩展桌面。对于 X11 会话，请将被控端和控制端都更新到 v0.8.8 或以上，重新连接后从串流工具栏的屏幕列表选择目标屏幕。如果仍然无法切换，请记下两端版本、当前会话是 X11 还是 Wayland、显示器数量以及切换时间，便于对照两端日志。

| 现象 / 错误提示 | 常见原因 | 排查与解决步骤 |
| --- | --- | --- |
| **本机被控中心提示「被控服务已停止」** | Windows 服务 `PiuLinkRustStream` 未运行 | 在首页 → **「本机被控中心」** 顶部状态栏直接点击一键 **「启动服务」** 按钮，或运行 `piulink-host service start --json`。 |
| **连接失败 / 防火墙拦截** | 第三方安全软件（火绒 / 360 / 腾讯电脑管家 / 卡巴斯基等）接管防火墙 | 检查诊断码：`FIREWALL_BLOCKED` / `FIREWALL_THIRD_PARTY_CONTROLLED` / `FIREWALL_MISSING_ENGINE` / `FIREWALL_MISSING_48011`。在对应安全软件中放行 TCP `48989`、`48011`、`48012` 与 UDP `48998–49000` 及 `piulink-stream-host.exe`。 |
| **等待播放器显示远端首帧超时 / 无物理屏黑屏** | 采集/编码失败、被控端无物理屏且未启用虚拟屏或 GPU 驱动异常 | 运行 `piulink-host vdev status --json` 检查是否提示 `DISPLAY_NOT_READY`，必要时通过 `piulink-host vdev create-vdd --json` 创建 MttVDD 虚拟屏；或在 **「本机被控中心 → 视频与编码」** 切换采集到 `wgc`/`ddx`、编码切到 `software` 复测。 |
| **异常断网后物理显示器仍黑屏或窗口遗留副屏** | 6 小时独占显示租约尚未到期，或应用窗口停留在已关闭的虚拟副屏坐标 | 运行 `piulink-host lease reset --json` 释放独占租约，配合 `piulink-host repair-desktop --json` 还原物理显示器拓扑，并用 `piulink-host recover-windows --json` 一键找回遗留窗口。 |
| **锁屏界面 / 登录前桌面黑屏** | Winlogon / Session 0 登录前桌面切换异常或权限边界拦截 | 运行 `piulink-host logs --source prelogin --level warn --json` 与 `piulink-host logs --source crash --json` 查看锁屏辅助日志，确认 `PiuLinkRustStream` 服务正常运行且 `48011` 锁屏自动解锁处于就绪状态。 |
| **TLS 证书不符 / 无法配对** | 重装被控端或残留旧配对凭证 | 在控制端设备菜单/连接失败弹窗点击 **「清除旧授权并重连」**，重新输入访问密码授权。 |
| **公网 P2P 邀请过期、打洞失败或跨网丢包抖动** | 系统时间偏差、虚拟网卡抢占、运营商 UDP 限速或双层对称 NAT | 双端已内置**服务器 `Date` 时钟锚定与 HTTP 400 自动纠偏重试**并优先走默认物理网关；可用 `piulink parse-invite "<邀请链接>" --json` 校验邀请、用 `piulink qos-probe --json` 实测 24 包真 STUN UDP 丢包与抖动、用 `piulink routes <主机> --probe-all --json` 择优线路。若双方均为双层对称 NAT，建议开启 IPv6 或配合组网工具直连。 |
| **与本机独立 Sunshine 共存确认** | 端口被手动改成 `47989` | 纯 Rust 整合版采用独立服务名 **`PiuLinkRustStream`** 与默认端口 **`48989`**，天然与独立 Sunshine 共存；若存在端口占用，在 **「本机被控中心 → 网络与传输」** 或 `piulink-host set-port default` 恢复 `48989`。 |
| **Windows 客户端启动缺少 WebView2** | 系统精简版缺少 Edge WebView2 Runtime | 联网自动安装或下载微软 Evergreen WebView2 离线包安装（Host 与 CLI 均不依赖 WebView2）。 |
| **Windows 安装报错 `0x80070643`** | 残留旧 MSI 状态或权限不足 | 以管理员身份运行整合安装包；或先执行官方清理脚本 `apps/windows-suite/PiuLink-Cleanup.ps1` 后重装。 |
| **Linux 播放器无法启动** | 纯 Wayland 会话未启用 XWayland | `piulink-linux-player` 依赖 **X11/XWayland**；请确认当前桌面环境已开启 XWayland 或切换至 X11 会话。 |
| **macOS 升级后无法控屏、控键鼠或缺虚拟麦** | 未签名 ZIP 升级后 TCC 权限需刷新，或未装 BlackHole 2ch | 确保应用位于 `/Applications/PiuLink.app`（避免 App Translocation），在「系统设置 → 隐私与安全性」重新开关 `PiuLink` 的「录屏与系统录音」与「辅助功能」；macOS 被控端接收远端麦克风需安装 **BlackHole 2ch**。 |
| **画面卡顿、掉帧、高延迟或声音断续** | 主机编码过载（`host_encode_ms > 8ms`）、客户端解码瓶颈（`avg_decode_ms > 10ms`）、渲染排队（`queue_render_ms > 12ms`）或网络 UDP 限速 | 在串流中点击 **HUD** 切换至 **「高级 HUD」**（自动每秒记录详细串流日志），结合 `piulink bundle --with-local-host --json` 与 `piulink qos-probe --json` 定量定位瓶颈，或点击 **「上传诊断日志」** 发给客服/开发者排查。 |

---

## 一点五、性能浮层（HUD）分级与自动日志规则（全 6 端统一）

PiuLink 全 6 端（Windows / macOS / Linux / Android / iOS / HarmonyOS）统一支持 **3 态 HUD 循环切换（关闭 → 简单 → 高级 → 关闭）**：

1. **简单 HUD**：展示紧凑关键指标（分辨率@FPS · 码率 · RTT · 丢帧率），保持零额外磁盘日志写入。
2. **高级 HUD**：完整显示视频编解码器、解码/音频后端、接收/解码/渲染 FPS、实际/目标码率、**主机编码耗时**、**客户端解码耗时**、**排队/绘制耗时**、RTT/抖动与端到端估算延迟；**开启高级 HUD 期间自动每秒记录详细串流日志**（也可通过 `piulink trace on` 开启）。
3. **自动停止与固定空间上限**：关闭高级 HUD、切回简单 HUD 或退出串流时**立即停止记录**；全局日志文件严格限制在固定大小（**4 MiB**）内自动滚动覆盖，长期使用轻量无负担。

---

## 二、一键上传 20 位诊断回执、离线诊断包与 AI 辅助排查

遇到卡顿、断流或跨网连接问题时，PiuLink 提供**在线 20 位脱敏回执**、**本地一键离线诊断包**与**零配置 AI MCP / Skill 接入**三种标准化排查方式：

### 1. 在线上传 20 位诊断回执（支持双端自动联合上传）
在控制端或被控端点击上传脱敏诊断日志（服务端保留 14 天、上限 2048 份，接口 `POST /piulink/v1/diagnostics`，自动抹除路径、IP、令牌与隐私信息并返回 **20 位十六进制回执号**）：

- **双端自动联合上传（全 6 端 + 主机端支持）**：当客户端与已配对被控端主机**同时在线且可通信**时，客户端上传日志后会自动经由 `48011` mTLS 加密通道触发主机同步上传本机诊断快照（`POST /v1/diagnostics/upload`，共享同一关联编号）；只需提供 **1 个 20 位回执号**（及可选的高级 HUD 截图）即可同时对齐双端日志。
- 若被控端离线或为无头服务器，也可在被控端单独点击上传或执行 `piulink-host upload-logs --dry-run --json` → `--yes` 获取独立回执号。

| 平台 | 上传与 AI Skill 导出入口 |
| --- | --- |
| **Windows** | **「客户端偏好 → 日志与诊断 → 上传脱敏诊断摘要」** 或 **「本机被控中心 → 文件与服务 → 上传诊断日志」**；两处均支持一键导出便携式 **`piulink-diagnose-skill.zip`**（或命令行运行 `piulink upload-logs` / `piulink-host upload-logs`） |
| **macOS** | 应用内设置 / 诊断页一键上传脱敏摘要，并支持统一导出便携式 **`piulink-diagnose-skill.zip`**（或命令行运行 `piulink-mac --cli skill install`） |
| **Android** | **「设置 → 编码、HDR 与超级屏幕 → 查看日志」**（上传脱敏诊断摘要并自动触发在线主机联合上传） |
| **iOS** | Matte 设置页底部 **「查看与上传诊断日志」**（含 MetricKit 崩溃诊断与联合上传） |
| **HarmonyOS** | **「设置 → 关于 / 性能与调试 → 诊断日志上传」**（支持联合上传） |
| **Linux** | 控制端支持复制诊断 JSON 或运行 `piulink-linux-client --json diagnose`；`piulink-linux-host` 已支持响应在线客户端触发的双端联合上传 |

### 2. 离线一键聚合诊断包与 AI Agent（MCP / Skill）零配置接入
在本地让 Claude Code、Codex、Cursor 或 Gemini CLI 协助排查时：
- **单命令离线诊断包（`piulink bundle`）**：运行 `piulink bundle --with-local-host --out piulink-bundle.json --json`，一次自动聚合脱敏后的客户端 `doctor`、`hud-log`、`trace-log` 与同机被控端 `summary` 快照，无需联网或服务端读取令牌。
- **便携式 Skill 包与 CLI 一键自举**：在 Windows 或 macOS 界面导出 **`piulink-diagnose-skill.zip`** 解压至 AI 工具的 `skills/` 目录，或直接执行 `piulink skill install --agent all --json` / `piulink-mac --cli skill install --agent all --json`（支持 `claude|codex|cursor|gemini|agents|all`）。
- **内置零依赖 MCP 服务（`mcp`）**：`piulink.exe mcp` 与 `piulink-host.exe mcp` 原生实现 `stdio` MCP 协议，无需安装 Node.js 或 Python 包装器即可在 Claude Code、Codex、Cursor、Gemini CLI 中直接挂载调用。

---

## 三、按真实源码校准的各端 CLI 自检命令

### 1. Windows 控制端 CLI（`piulink.exe`）
```powershell
piulink.exe bundle --with-local-host --json   # 一键导出客户端 + 同机被控端脱敏聚合包
piulink.exe doctor --strict-exit --json       # 结构化健康结论（0 健康 / 4 降级 / 3 故障）
piulink.exe qos-probe --json                  # 24 包真 STUN UDP 丢包率、抖动与限速探测
piulink.exe hud-log --lines 20 --json         # 查看最近解码分辨率、FPS 与编解码/排队耗时
piulink.exe trace status --json               # 查看或开关（on/off/clear）每秒级详细串流跟踪
piulink.exe trace-log --lines 30 --json       # 读取每秒级详细串流日志
piulink.exe routes <主机> --probe-all --json  # 并行探测目标主机所有候选连接线路
piulink.exe parse-invite "<邀请链接>" --json  # 本地校验并解析 P2P 邀请链接
piulink.exe skill install --agent all --json  # 一键安装 AI 诊断 Skill
piulink.exe mcp                               # 启动内置客户端 stdio MCP 服务
```

### 2. Windows 被控端 CLI（`piulink-host.exe`）
```powershell
piulink-host.exe summary --strict-exit --json # 一页式主机健康结论、端口、屏幕与编码器摘要
piulink-host.exe check --strict-exit --json   # 服务、双栈监听、防火墙、音频/虚拟麦、显卡完整自检
piulink-host.exe displays --lines 30 --json   # 活跃物理屏/虚拟屏清单 + display-recovery.log 轨迹
piulink-host.exe stream-log --lines 40 --json # 串流编码器选择、采集模式切换与错误摘要
piulink-host.exe vdev status --json           # 查看/管理（create-vdd/install-vdd/install-mic）虚拟驱动
piulink-host.exe service status --json        # 查看/启停（start/stop/restart/refresh）被控服务
piulink-host.exe lease status --json          # 查看或重置（lease reset）6 小时独占显示租约
piulink-host.exe recover-windows --json       # 将遗留在虚拟副屏的窗口一键归位至主屏
piulink-host.exe repair-desktop --json        # 修复并还原物理显示器桌面拓扑
piulink-host.exe logs --source prelogin --level warn --json # 按源（stream/host/prelogin/crash/recovery）查日志
piulink-host.exe upload-logs --dry-run --json # 无头主机两阶段脱敏日志预览与上传
piulink-host.exe mcp                          # 启动内置被控端 stdio MCP 服务
```

### 3. macOS 内置 CLI（`piulink-mac --cli`）
```bash
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --cli doctor --strict-exit --json
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --cli check --json
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --cli logs --lines 40 --json
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --cli port --json
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --cli set-port 48989
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --cli probe <host[:port]> --json
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --cli skill install --agent all --json
```

### 4. Linux CLI（`piulink-linux-client` & `piulink-linux-host`）
```bash
piulink-linux-client --json diagnose
piulink-linux-client --json probe <host> --port 48011
piulink-linux-client --json displays <host> --port 48011
piulink-linux-client --json parse-invite "<invite-url>"
piulink-linux-client --json p2p-stream "<invite-url>" --headless-frames 30 --password-stdin
piulink-linux-client --json local-host status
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
