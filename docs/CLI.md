# PiuLink 跨平台 CLI 与 AI 诊断接口手册

PiuLink 在桌面端提供纯 Rust 无状态命令行工具，支持自动化运维、CI 健康门禁、零依赖内置 MCP 服务以及外部 AI 助手（Claude Code、Codex、Cursor、Gemini CLI、Antigravity）一键诊断。

## 安装位置与调用方式

Windows 整合安装包同时提供控制端 `piulink.exe` 与被控端 `piulink-host.exe`（控制端便携包同样内置 `piulink.exe`）：

```powershell
$client  = "$env:ProgramFiles\ATIPiu Labs\PiuLink Client\piulink.exe"
$hostCli = "$env:ProgramFiles\ATIPiu Labs\PiuLink Host\piulink-host.exe"
& $client --help
& $hostCli --help
```

macOS 与 Linux 端路径：

```bash
# macOS 应用包内置统一 CLI
/Applications/PiuLink.app/Contents/MacOS/piulink-mac --cli doctor --json

# Linux 控制端与被控端 CLI
piulink-linux-client --json diagnose
piulink-linux-host --help
```

---

## 一、Windows 控制端 CLI（`piulink.exe`）

### 1. 诊断、遥测、AI Skill 与 MCP 子命令

| 命令 | 用途 |
| --- | --- |
| `bundle [--with-local-host\|--no-local-host] [--out FILE] [--json]` | **一键离线诊断聚合包**：单次输出脱敏后的客户端 `doctor`、最近 `hud-log`、`trace-log` 以及同机被控端 `piulink-host summary`（检测到同机安装时自动附带，无需诊断服务端读取令牌）。 |
| `doctor [--strict-exit] [--json]` | 无状态客户端全景健康自检：返回 `overallStatus`（`healthy`/`degraded`/`unhealthy`）、`findings[].suggestedCommand`、版本、粗粒度系统环境、已保存主机数、自定义端口、最新 HUD 摘要、串流事件、ERROR/WARN 事件与详细日志状态。 |
| `status [--json]` | 查看客户端版本、粗粒度运行环境、已保存主机数量与自定义端口配置。 |
| `diagnose [--json] [--upload] [--dry-run] [--yes] [--description TEXT]` | 无状态输出仅含应用元数据与白名单事件码的诊断 JSON；配合 `--upload --dry-run` 本地预览，经用户确认后加 `--yes` 上传。 |
| `upload-logs [--json] [--dry-run] [--yes] [--description TEXT]` | 两阶段隐私确认上传：先用 `--dry-run --json` 本地生成脱敏负载预览，用户明确授权后传入 `--yes` 上传；已配对被控端在线时自动通过 `48011` mTLS 触发双端联合上传。 |
| `tunnel [--json]` | 检测本地临时 UDP 端口绑定、真实 STUN UDP Binding 连通性与 STUN TCP 回退延迟。 |
| `qos-probe [host[:port]] [--json]` | 发送 **24 个真实 RFC 5389 STUN UDP 探测包**（8 个基线包 + 16 个突发包），定量测量丢包率、RTT、抖动与运营商/路由器 UDP 限速（`policedSuspected`）。 |
| `hud-log [--lines N] [--json]` | 读取最近 `N` 条（`1..200`，默认 `20`）`stream-hud.jsonl` 记录，并汇总最新一帧的解码分辨率、编码格式、接收/渲染帧率、码率、RTT、主机编码耗时、客户端解码耗时与渲染排队耗时。 |
| `trace <on\|off\|status\|clear> [--json]` | 开启、关闭、查询或清理每秒级详细串流跟踪日志（`debug-trace.flag` / `PIULINK_STREAM_TRACE=1`，与高级 HUD 共用 **4 MiB** 滚动空间上限）。 |
| `trace-log [--lines N] [--json]` | 查看最新 `stream-trace-<pid>.jsonl` 的每秒级详细串流指标记录（默认 `30` 条，上限 `200` 条）。 |
| `stream-stats [--json]` | 筛选最近的串流、解码器、帧率与码率事件。 |
| `logs [--lines N] [--json]` | 查看最近 `N` 条（默认 `30`）本地客户端脱敏诊断事件。 |
| `skill <show\|status\|install> [--agent claude\|codex\|cursor\|gemini\|agents\|all] [--path DIR] [--json]` | 查看内置 `piulink-diagnose` Skill 原文、检查各 AI 工具安装状态，或一键自举安装到指定 AI Agent 技能目录。 |
| `mcp` | 通过标准输入输出（`stdio`）启动零外部依赖的内置客户端 MCP 服务，供 Claude Code / Codex / Cursor / Gemini CLI 直接挂载调用。 |
| `version [--json]` | 显示客户端 CLI 版本号、操作系统与 CPU 架构。 |

### 2. 主机管理、路由择优、偏好配置与串流子命令

| 命令 | 用途 |
| --- | --- |
| `hosts [--json]` | 读取当前 Windows 用户在 PiuLink Client 保存的主机列表、地址与配置 ID。 |
| `discover [--json]` | 在局域网通过 mDNS 发现可用 Host。 |
| `probe <host[:port]> [--json]` | 探测目标 Host 的串流 TCP 端口与 `/serverinfo` 可达性及耗时。 |
| `routes <host> [--probe-all] [--json]` | 列出指定已保存主机的全部候选路由（局域网 IPv4/IPv6、组网地址、P2P 邀请线路），加 `--probe-all` 并行实测各线路连通性与延迟。 |
| `parse-invite <invite> [--json]` | 本地解析并校验 `piulink://` 邀请链接格式、剩余有效期、打洞节点列表与端口信息（纯只读，不修改已保存主机）。 |
| `prefs <show\|get\|set\|reset> [host] [选项] [--json]` | 查看、修改或重置全局及单主机串流偏好（如 `--resolution`、`--fps`、`--bitrate`、`--auto-bitrate balanced\|stable\|quality`、`--codec auto\|h264\|hevc\|av1`、`--hdr on\|off`、`--vsync on\|off`）。 |
| `apps <host> [--json]` | 列出已配对 Host 发布的应用清单。 |
| `displays <host> [--json]` | 通过 Companion mTLS 读取已配对 Host 的物理屏/虚拟屏清单、设备 ID、缩放比例与分辨率模式。 |
| `stream <host> <app> [选项]` | 启动串流会话并等待窗口关闭。支持 `--resolution WxH`、`--fps N`、`--bitrate KBPS`、`--display-id ID`、`--display-mode windowed\|fullscreen\|borderless`、`--auto-bitrate balanced\|stable\|quality`、`--password` / `--password-stdin`。 |
| `quit <host>` | 请求已配对 Host 结束当前正在串流的应用。 |
| `wake <host> [mac]` | 使用已保存的 MAC 地址或显式传入的 `[mac]` 发送 Wake-on-LAN 魔术包。 |

`<host>` 支持已保存的主机名称、配置 UUID、IPv4、`[IPv6]`、主机名（含 Tailscale 域名）或带引号的 Host 邀请链接。连接身份与同一 Windows 用户下的 PiuLink Client 图形界面共用：

```powershell
& $client bundle --with-local-host --json
& $client qos-probe --json
& $client routes my-host --probe-all --json
& $client prefs set my-host --codec hevc --auto-bitrate balanced --json
& $client stream my-host Desktop --resolution 2560x1440 --fps 120 --bitrate 50000
```

---

## 二、Windows 被控端 CLI（`piulink-host.exe`）

在运行被控端的 Windows 电脑上执行（读取诊断快照在普通用户权限下即可完成；启停系统服务或安装虚拟驱动时使用管理员权限 PowerShell）：

| 命令 | 用途 |
| --- | --- |
| `summary [--strict-exit] [--json] [--pipe-name <name>]` | **主机端首选一页式摘要**：聚合 `overallStatus`、`findings[].suggestedCommand`、`PiuLinkRustStream` 服务状态、基础端口与 Companion `48011`、显示器拓扑、恢复日志尾部与最近编码器选择。 |
| `check [--strict-exit] [--json] [--pipe-name <name>]` | 无状态完整连接与环境自检：服务、IPv4/IPv6 端口监听、防火墙规则（含第三方安全软件接管识别）、音频输出与虚拟麦克风、UDP 打洞绑定与显卡适配器。 |
| `doctor [--strict-exit] [--json]` | 深度引擎、网络、防火墙、显卡硬件编码与桌面显示拓扑诊断快照。 |
| `status [--json] [--pipe-name <name>]` | 通过本地命名管道读取运行中 Host 的就绪状态、邀请开关、基础端口、活动串流数与证书指纹。 |
| `displays [--lines <n>] [--json]` | 输出当前活跃的物理屏/虚拟屏清单、`display-recovery.log` 恢复轨迹（`SESSION_RESP` / `CAPTURE_OK` / `RESIZE_VIDEO_OK`）及虚拟驱动状态提示。 |
| `stream-log [--lines <n>] [--json]` | 解析并摘要 `stream-host.log`（最近选用的硬件/软件编码器、采集路径 `wgc`/`ddx`、分辨率切换确认、动态码率 ACK 以及错误/警告行）。 |
| `port [--json]` | 查看当前基础 HTTP 端口（默认 `48989`）、全部派生串流端口及固定 Companion 端口（`48011` / `48012`）。 |
| `set-port <1024-65514\|default>` | 修改基础 HTTP 端口（自动避开 `48011–48013`）或恢复默认 `48989`；修改后配合 `piulink-host service restart` 生效。 |
| `vdev [status\|create-vdd\|disable-vdd\|install-vdd\|install-mic] [--json]` | 查询或管理 MttVDD 超级隐私虚拟显示器与 PiuLinkMic 虚拟麦克风驱动。 |
| `service [status\|start\|stop\|restart\|refresh] [--json]` | 查看、启动、停止、重启 `PiuLinkRustStream` 服务或热刷新运行配置。 |
| `lease [status\|reset] [--json] [--pipe-name <name>]` | 查看或重置残留的 6 小时独占显示/超级屏租约（解决异常断网后物理屏保持熄灭或锁定虚拟拓扑）。 |
| `recover-windows [--json] [--pipe-name <name>]` | 将遗留在虚拟副屏或已断开显示器坐标上的应用窗口一键归位至当前主屏幕。 |
| `repair-desktop [--json] [--pipe-name <name>]` | 执行完整桌面拓扑修复，还原保存的物理显示器开关、分辨率、刷新率与缩放比例。 |
| `end-stream [--json] [--pipe-name <name>]` | 立即结束当前被控端活动应用与串流会话。 |
| `prefs [show\|set\|reset] [选项] [--json]` | 读取或更新被控端采集后端（`wgc`/`ddx`）、编码器偏好、超级屏隔离、10Hz 静态降载与公网直连开关。 |
| `invite [status\|create\|revoke] [--json]` | 查看公网 P2P 直连邀请状态、生成短效邀请链接或吊销当前邀请。 |
| `devices [list\|trust\|untrust\|disconnect\|remove] [id] [--json]` | 查看已配对控制端设备、切换免批信任状态、断开指定设备活动会话或移除配对授权。 |
| `approvals [list\|approve\|reject] [id] [--json]` | 查看、批准或拒绝待处理的单次连接审批请求。 |
| `probe <host[:port]> [--json]` | 从主机端探测目标 Host 的 TCP 端口与 `/serverinfo` 响应。 |
| `logs [--source <all\|stream\|host\|prelogin\|crash\|recovery>] [--level <all\|warn\|error>] [--lines <n>] [--json]` | 多源分级日志读取：支持按串流引擎、主控伴侣、锁屏/登录前辅助进程、崩溃现场或显示恢复日志精准筛选 `warn`/`error`。 |
| `upload-logs [--dry-run] [--yes] [--correlate <id>] [--description <text>] [--json]` | 无头/独立主机端两阶段脱敏日志上传：先 `--dry-run --json` 本地预览，用户确认后 `--yes` 提交，可通过 `--correlate <id>` 关联客户端回执或会话编号。 |
| `mcp` | 通过 `stdio` 启动零外部依赖的内置被控端 MCP 服务，向 AI Agent 暴露主机自检与桌面修复工具。 |
| `version [--json]` | 查看 `piulink-host` 版本与构建目标信息。 |

---

## 三、macOS 与 Linux 跨平台 CLI 概览

### 1. macOS（`piulink-mac --cli`）

macOS 端统一通过应用包内 `/Applications/PiuLink.app/Contents/MacOS/piulink-mac --cli <子命令>` 调用（纯 Rust 架构，无外部运行时依赖）：

| 命令 | 用途 |
| --- | --- |
| `piulink-mac --cli doctor [--strict-exit] [--json]` | 输出 macOS 客户端与内置 `PiuLinkHost` 全景诊断（含录屏/辅助功能 TCC 权限、App Translocation 检查、BlackHole 2ch 虚拟声卡与端口状态）。 |
| `piulink-mac --cli check [--strict-exit] [--json]` | 快速执行主机与网络连通性自检。 |
| `piulink-mac --cli logs [--lines <n>] [--json]` | 查看最近的脱敏运行与主机日志（`~/Library/Application Support/PiuLink/host.log`）。 |
| `piulink-mac --cli port [--json]` / `set-port <1029-65514\|default>` | 查看或修改 macOS 被控端基础端口（默认 `48989`）。 |
| `piulink-mac --cli probe <host[:port]> [--json]` | 探测远端 Host 端口可达性。 |
| `piulink-mac --cli skill <show\|status\|install> [--agent ...] [--json]` | 查看或一键安装内置 `piulink-diagnose` AI 诊断技能包。 |

### 2. Linux（`piulink-linux-client` & `piulink-linux-host`）

Linux 整合套件包含控制端 CLI `piulink-linux-client`（别名 `piulink-linux`，支持全局 `--json` 与 `--data-dir <dir>`）和被控端守护进程 `piulink-linux-host`：

| 命令 | 用途 |
| --- | --- |
| `piulink-linux-client --json diagnose` | 检查 X11/XWayland 会话、`/dev/dri/renderD128` VA-API/NVENC 编解码、音频与内置本机 Host 状态。 |
| `piulink-linux-client --json probe <host> [--port 48011]` | 探测目标主机 Companion `48011`（Marker `0x02`）证书指纹与连通性。 |
| `piulink-linux-client --json displays <host> [--port 48011]` | 读取目标主机 Companion `48011`（Marker `0x03`）显示器清单与分辨率模式。 |
| `piulink-linux-client --json parse-invite <url>` | 本地校验并解码 P2P 直连邀请链接。 |
| `piulink-linux-client --json p2p-stream <invite-url> [--headless-frames <N>] [--password-stdin]` | 通过邀请链接建立 P2P 隧道并支持无头解码指定帧数（`--headless-frames`）快速验收链路。 |
| `piulink-linux-client --json local-host [status\|start\|stop\|mode <desktop\|niri\|headless>\|invite ...]` | 管理内置 Linux 本机被控端服务与会话模式（运行日志位于 `${XDG_STATE_HOME:-~/.local/state}/piulink/host.log`）。 |
| `piulink-linux-host access-password status` / `set-port <1024-65514>` | 查看访问密码配置状态或修改 Linux 被控端基础监听端口。 |

---

## 四、确定性退出码与 `--strict-exit` 规范

所有支持 `--json` 的命令均将结构化 JSON 输出到标准输出（`stdout`），错误信息输出到标准错误（`stderr`）：

| 退出码 | 默认模式含义 | 开启 `--strict-exit` 时（`doctor` / `check` / `summary`） |
| --- | --- | --- |
| `0` | 命令成功执行并完成快照采集 | `overallStatus == "healthy"`（各项核心指标健康） |
| `4` | — | `overallStatus == "degraded"`（可串流但存在降级警告，见 `findings[].suggestedCommand`） |
| `3` | — | `overallStatus == "unhealthy"`（服务未运行、端口被占或无可用显示器等阻塞故障） |
| `1` | 操作失败（含 `piulink-host probe` 未连通、`repair-desktop` 失败） | 命令本身执行报错 |
| `2` | 客户端 `piulink probe` 未连通、`tunnel`/`qos-probe` UDP 不可达，或非交互 `upload-logs` 等待 `--yes` 授权 | 同左 |
| `64` | 命令行参数或语法错误 | 同左 |
| `130` | 用户通过 `Ctrl+C` 取消等待或结束串流 | 同左 |

---

## 五、内置 MCP 服务、AI Skill 自举与两阶段脱敏上传规范

仓库内置模块化跨平台诊断手册 [`skills/piulink-diagnose/SKILL.md`](../skills/piulink-diagnose/SKILL.md) 及其按平台拆分的 `references/` 深度参考库。

### 1. 一键安装 Skill 与配置零依赖 MCP

```powershell
# 一键安装 piulink-diagnose 到 Claude Code、Codex、Cursor、Gemini CLI 及通用 ~/.agents 目录
& $client skill install --agent all --json
```

在 Claude Code（`.mcp.json`）、Cursor（`.cursor/mcp.json`）或 Gemini CLI（`~/.gemini/settings.json`）中可直接挂载内置 `stdio` MCP 服务：

```json
{
  "mcpServers": {
    "piulink-client": {
      "command": "C:\\Program Files\\ATIPiu Labs\\PiuLink Client\\piulink.exe",
      "args": ["mcp"]
    },
    "piulink-host": {
      "command": "C:\\Program Files\\ATIPiu Labs\\PiuLink Host\\piulink-host.exe",
      "args": ["mcp"]
    }
  }
}
```

### 2. 两阶段隐私确认上传与多端 20 位回执联合排查

客户端与主机端 CLI 上传均遵循透明的**两阶段预览确认流程**：

```powershell
# 第一阶段：纯本地生成脱敏预览（零网络请求，自动抹除路径、IP、令牌与邀请链接）
& $client upload-logs --dry-run --json --description "切换超级屏分辨率后黑屏"
& $hostCli upload-logs --dry-run --json --description "切换超级屏分辨率后黑屏"

# 第二阶段：将 payload 展示给用户并获得明确同意后，传入 --yes 执行上传
& $client upload-logs --yes --json --description "切换超级屏分辨率后黑屏"
```

当已配对的被控端在线时，客户端上传会自动经由 `48011` mTLS 通知被控端执行双端联合上传；无头或离线被控端也可单独执行 `piulink-host upload-logs --yes --correlate <关联号> --json`。拿到两端 **20 位十六进制 `receipt` 回执号**后，拥有读取权限的诊断端可通过 `GET /piulink/v1/diagnostics?receipts=<host_receipt>,<client_receipt>&priority_only=1` 秒级对齐双端时间线。

---

## 六、从源码编译运行

```powershell
cargo run --manifest-path apps/windows-host/rust-host/Cargo.toml --release --bin piulink-host -- summary --json
cargo run --manifest-path apps/windows-client/rust-client/Cargo.toml --release --bin piulink -- bundle --with-local-host --json
```

运行 `stream` 串流命令时，请确保 `piulink.exe` 同目录下包含纯 Rust 播放器组件（`PiuLink-Stream-Rust.exe`），可直接使用 Windows 整合安装包或运行 `apps/windows-client/installers/Build-Client.ps1` 构建完整目录。
