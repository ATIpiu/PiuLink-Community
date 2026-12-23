# PiuLink Windows CLI

Windows 整合安装包会安装控制端的 `piulink.exe` 和被控端的 `piulink-host.exe`。可从各自的安装目录运行，或在 PowerShell 中使用完整路径。另行构建的控制端便携包也附带 `piulink.exe`。

```powershell
$client = "$env:ProgramFiles\ATIPiu Labs\PiuLink Client\piulink.exe"
$hostCli = "$env:ProgramFiles\ATIPiu Labs\PiuLink Host\piulink-host.exe"
& $client --help
& $hostCli --help
```

## 客户端

| 命令 | 用途 |
| --- | --- |
| `hosts [--json]` | 读取当前 Windows 用户在 PiuLink Client 保存的主机列表与配置 ID。 |
| `discover [--json]` | 在局域网发现 Host。 |
| `probe <host> [--json]` | 检查 Host 的 GameStream TCP 端口。 |
| `apps <host> [--json]` | 列出已配对 Host 发布的应用。 |
| `displays <host> [--json]` | 通过配对证书读取 Host 的屏幕、设备 ID 和支持的模式。 |
| `stream <host> <app> [选项]` | 启动串流窗口，等待窗口关闭。 |
| `quit <host>` | 请求 Host 结束当前应用。 |
| `wake <host> [mac]` | 使用保存的 MAC 地址或传入的 MAC 地址发送 Wake-on-LAN 包。 |
| `diagnose [--json] [--upload] [--dry-run] [--yes] [--description TEXT]` | 无状态输出仅含应用信息与脱敏事件码的诊断 JSON；加 `--upload --dry-run` 仅本地预览，经确认后加 `--yes` 上传。 |
| `upload-logs [--json] [--dry-run] [--yes] [--description TEXT]` | 先用 `--dry-run --json` 无状态生成脱敏预览，经用户明确允许后再传入 `--yes` 上传客户端日志。 |

`<host>` 支持保存的名称、配置 ID、IPv4、IPv6 或主机名，包括 Tailscale 地址。重名时用 `hosts` 列出的 ID。指定端口时用 `host:port` 或 `[IPv6]:port`。连接身份与同一 Windows 用户下的 PiuLink Client 图形界面共用。首次连接启用了设备授权的 Host 时，请先在图形客户端完成密码验证、主机确认或邀请链接授权。

```powershell
& $client discover --json
& $client apps my-host
& $client displays my-host --json
& $client stream my-host Desktop --resolution 1920x1080 --fps 60 --bitrate 20000
```

`stream` 默认读取保存的串流配置，直接使用未保存的地址时采用客户端默认值。可用 `--resolution`、`--fps`、`--bitrate`（Kbps）、`--display-id` 和 `--display-mode` 覆盖单次连接。显示模式支持 `windowed`、`fullscreen` 和 `borderless`。

启用了访问审批的 Host 会识别已配对设备。Host 要求单次审批时，请在受控电脑端确认。如果还需要验证 Host 身份或输入密码，请先在图形客户端连接。关闭窗口或按 Ctrl+C 断开本地串流，需要结束 Host 上的应用时执行 `quit`。

## 主机

在运行 Host 的电脑上，以安装并配置了 PiuLink 被控端的 Windows 用户运行命令。

| 命令 | 用途 |
| --- | --- |
| `doctor [--json]` | 检查引擎、网络、防火墙与显卡，输出诊断快照。 |
| `check [--json] [--pipe-name <name>]` | 运行无状态完整连接自检（端口、监听、服务、本地管道与设备状态）。 |
| `status [--json] [--pipe-name <name>]` | 通过本地管道查看当前运行中的 Host 就绪状态、邀请开关、端口、活动串流数与指纹。 |
| `port [--json]` | 查看当前基础 HTTP 端口及全部派生端口。 |
| `set-port <1024-65514\|default>` | 修改基础 HTTP 端口或恢复默认值（`48989`）。 |
| `probe <host[:port]> [--json]` | 探测目标 Host 的 TCP 端口与 `/serverinfo` 可达性。 |
| `logs [--lines <n>] [--json]` | 查看最近的 Host 本地诊断日志。 |
| `end-stream [--pipe-name <name>]` | 结束当前 PiuLink 应用和串流。 |
| `repair-desktop [--pipe-name <name>]` | 调用 Host 的桌面恢复流程。 |

```powershell
& $hostCli doctor --json
& $hostCli check --json
& $hostCli status
```

支持 `--json` 的命令将 JSON 输出到标准输出，错误写到标准错误：

- **客户端 `piulink.exe`**：退出码 `0` 表示成功，`1` 表示执行失败，`2` 表示 `probe` 未连通、`tunnel` 本地 UDP 绑定失败或非交互 `upload-logs`/`diagnose --upload` 缺少 `--yes`，`64` 表示用法错误，`130` 表示取消正在等待或串流的命令。
- **主机端 `piulink-host.exe`**：退出码 `0` 表示命令执行成功（`doctor` 与 `check` 成功采集快照后均返回 `0`，具体就绪状态请检查输出中的字段），`1` 表示执行失败、`probe` 未连通或 `repair-desktop` 失败，`64` 表示用法错误。

## 本地 AI + CLI 无状态诊断与 Skill 规范

为了让 Claude Code / Codex / 本地大模型稳定协助排查问题，客户端 `piulink` 与主机端 `piulink-host` 的诊断命令均采用**无状态单次 JSON 接口**，仓库同时提供标准化的跨 Agent 技能说明 [PiuLink AI 诊断 Skill](../skills/piulink-diagnose/SKILL.md)：

```powershell
# 1. 只读无状态探测（不读取 stdin、不做网络上传）
& $client diagnose --json
& $hostCli check --json
& $hostCli doctor --json

# 2. 客户端生成上传负载的脱敏预览（--dry-run 完全本地运行）
& $client upload-logs --dry-run --json --description "切换分辨率后超时"
```

如需将脱敏摘要上传以便进一步排查，AI 必须先把 `--dry-run --json` 返回的 `payload`（仅含版本号、粗粒度系统/架构信息与优先保留 ERROR/WARN 的事件码白名单，不含用户名、电脑名、IP 地址、密钥、邀请链接或文件路径）展示给用户；非交互管道未传 `--yes` 时会以退出码 `2` 拒绝上传，**仅在用户明确允许后**才通过交互确认或传入 `--yes` 发起上传（CLI `upload-logs` 由客户端 `piulink.exe` 提供；主机端如需上传脱敏日志，请在 PiuLink Host 图形界面点击「上传诊断日志」）：

```powershell
& $client upload-logs --yes --json --description "切换分辨率后超时"
```

排查连接或串流问题时，建议优先筛选 `ERROR`/`WARN` 报错事件（避免整份全量日志粘贴），并在需要双端对照时同时收集电脑端与手机端/另一端上传后的 20 位 `receipt` 回执编号，通过受鉴权的只读诊断查询接口（`GET /piulink/v1/diagnostics?receipts=<id1>,<id2>&priority_only=1`）进行多端联合排查。详情见 [PiuLink AI 诊断 Skill](../skills/piulink-diagnose/SKILL.md)。

## 从源码运行

```powershell
cargo run --manifest-path apps/windows-host/rust-host/Cargo.toml --release --bin piulink-host -- status
cargo run --manifest-path apps/windows-client/rust-client/Cargo.toml --release --bin piulink -- hosts --json
```

串流命令需要与 `piulink.exe` 放在同一目录的 Rust 播放器。可使用 Windows 整合安装包安装的版本，或按 Windows 客户端的构建流程生成完整便携包。
