# 常见问题与自助排查手册

## 一、快速定位决策表

| 现象 / 报错字段 | 可能原因 | 建议处理方式 |
| --- | --- | --- |
| **连不上 / 提示主机离线或超时** | 被控端 `PiuLinkRustStream` 服务未启动、设备休眠或防火墙拦截 | 确认被控端已打开「允许连接本机」；Windows 检查 `PiuLinkRustStream` 服务是否运行，并核对默认端口（串流基础 `48989`、证书授权 `48011`、文件传输 `48012`）。 |
| **首帧超时（`等待播放器显示远端首帧超时` / `远端连接在显示首帧前中断`）** | 被控端无物理显示器且未启用虚拟屏、处于锁屏/编码异常，或防火墙放行了 TCP 却拦截了 **UDP 媒体端口** | 确认被控端桌面已解锁或虚拟屏正常；检查防火墙是否同时放行 TCP 与 UDP 媒体端口；Windows 旧版无头隔离失败请升级至 **`0.2.318+`**。 |
| **设备在线但开流被拒（HTTP 403）** | 电脑处于锁屏/PIN 界面、刚重启伴随组件尚未就绪、显示准备未完成，或设备证书未认证 | **不要仅凭通用 403 提示就直接删除配对**。先确认电脑已解锁且 PiuLink 被控端正常运行后重试；仅当明确提示证书未认证（`unauthenticated`）或电脑端已移除该设备时，再删除旧记录重新配对。 |
| **授权失败 / `tls` 证书不符或 `rejected`** | 输错 3 次密码、被控端拒绝，或重装系统/重置证书导致配对证书不一致 | 核对主机连接密码；若提示`邀请主机与本机保存的配对证书不符`，请在**控制端删除原设备记录后重新扫码/输入地址配对**，并在被控端「安全与已配对设备」清理旧记录。 |
| **PiuLink 串流服务等待启动** | 本机安装了独立版 Sunshine 且占用了相同串流端口 | 在「本机服务与诊断」查看冲突提示；停用或卸载独立 Sunshine 后，PiuLink 会自动启动引擎。 |
| **连接后黑屏 / 断开后虚拟显示器残留** | 无物理信号输出或异常断开导致显示拓扑未还原 | 在被控端 PowerShell 运行 `& "$env:ProgramFiles\ATIPiu Labs\PiuLink Host\piulink-host.exe" displays --json`（如自定义安装目录请替换为实际路径）查看，并执行 `repair-desktop` 恢复桌面。 |
| **无显示器被控端报 `Failed to isolate selected display exclusively`** | 旧版（`0.2.317` 及更早）电脑端对无头/单虚拟屏主机仍强制执行独占隔离导致失败 | 升级 Windows 被控端至 **`0.2.318+`** 即可修复。 |
| **播放器报错 `重叠 I/O 操作在进行中 (os error 997)`** | 旧版（`0.2.317` 及更早）在带代理/加速器/WFP 驱动的 Windows 上收包切换阻塞态触发 `WSA_IO_PENDING` | 升级 Windows 整合版至 **`0.2.318+`** 即可修复。 |
| **有画面但无声音** | 音频输出设备或虚拟声卡未就绪 | 在被控端 PowerShell 运行 `& "$env:ProgramFiles\ATIPiu Labs\PiuLink Host\piulink-host.exe" audio --json`（如自定义安装目录请替换为实际路径）检查当前活动音频设备。 |
| **P2P 公网直连失败** | 双方处于严格对称型 NAT，或 UDP/STUN/ICE 被防火墙拦截 | 使用诊断工具检查隧道状态；必要时改用已知公网地址或 Tailscale 等组网工具。 |
| **开启热点直连后原 Wi-Fi 断线重连** | 单无线网卡（如 MT7902 等）同时充当移动热点与 Wi-Fi 客户端时的硬件/驱动限制 | 建议电脑接入有线网口再开启热点直连，或改用同一局域网 Wi-Fi 直连。 |
| **Windows 安装失败报 `0x80070643`** | 安装阶段 `PiuLinkRustStream` 服务启动异常、旧版独立 Sunshine 占用端口，或被安全策略拦截 | 先停用或卸载旧版/冲突的独立 Sunshine，并检查安装 `/log` 日志与 Windows「系统」事件日志中的 Service Control Manager（SCM）记录定位具体报错；仅在确认被安全软件拦截特定组件后，按安全软件正规规则为该路径添加排除项后重试。 |
| **国产 / 精简 Windows 提示缺失 WebView2** | 系统精简或断网导致在线安装 `MicrosoftEdgeWebview2Setup.exe` 失败 | 从有网设备下载微软 **WebView2 常青独立安装程序（Evergreen Standalone Installer x64）** 离线安装，或配置 Fixed Version；仅作被控端时无需 Client GUI，也可由另一端使用 `/piulink/web` 临时控制。 |

---

## 二、一键上传脱敏诊断日志（推荐优先使用）

排查连接或首帧问题时，**无需手动复制整份日志**。在应用图形界面点击上传诊断日志后，系统会自动脱敏（不包含用户名、主机名、IP、密码或密钥），优先保留 `ERROR` / `WARN` 及 `connect.*` / `crash.*` 关键事件，并生成 **20 位十六进制（hex）回执编号**。

> **双端联合排查建议**：遇到连接、黑屏或首帧超时问题时，建议**在被控端（电脑端）与控制端（手机/电脑端）同时点击上传诊断日志**，并将两端的 20 位回执编号一并提供，以便对照双端握手与媒体流日志快速定位。

- **Windows**：打开 PiuLink 设置或被控端界面 → 点击 **「上传诊断日志」**，记录或复制 20 位回执编号。
- **Android**：打开 **「设置 → 诊断日志（查看运行日志） → 上传诊断日志」**，确认脱敏摘要后提交并复制 20 位回执编号。
- **macOS**：打开 **「设置 → 日志与诊断 → 上传脱敏诊断摘要」**。
- **iOS**：打开 **「设置 → 查看与上传诊断日志」**。
- **HarmonyOS**：打开 **「设置 → 诊断日志上传」**（上传成功后自动复制回执编号）。
- **Linux**：暂不支持一键回执上传，可在 **「诊断与更新」** 中复制诊断 JSON，或运行 `piulink-suite doctor --json` / `piulink-linux-host doctor --json`（被控端日志位于 `~/.local/share/piulink/logs/host.log`）。

---

## 三、命令行（CLI）只读自助诊断

### 1. Windows CLI
Windows 整合版自带控制端与被控端只读诊断 CLI，不会修改任何隐私配置：

```powershell
$client  = "$env:ProgramFiles\ATIPiu Labs\PiuLink Client\piulink.exe"
$hostCli = "$env:ProgramFiles\ATIPiu Labs\PiuLink Host\piulink-host.exe"
```

- **控制端排查**：
  ```powershell
  & $client status --json
  & $client tunnel --json
  & $client diagnose --json
  & $client logs --lines 30 --json
  ```
- **被控端排查**：
  ```powershell
  & $hostCli check --json
  & $hostCli doctor --json
  & $hostCli displays --json
  & $hostCli audio --json
  & $hostCli tunnel --json
  ```
- **CLI 脱敏日志预览与上传**：
  ```powershell
  # 1. 本地预览即将上传的脱敏内容（无网络请求）
  & $client upload-logs --dry-run --json --description "简述故障现象"

  # 2. 确认无隐私信息后手动授权上传并获取 20 位回执编号
  & $client upload-logs --yes --json --description "简述故障现象"
  ```

### 2. Linux CLI
```bash
piulink-suite doctor --json
piulink-linux-host doctor --json
```

## PiuLink Assist 只读协助（内测）

仅在与可信人工客服私聊时使用。双击 PiuLink-Assist.exe，把 8 位连接码私发给客服，切勿贴到群聊。连接码有效期 10 分钟，匹配一次即失效。程序需要出站访问 TCP 443，无需安装、管理员权限或开放入站端口。

核对客服身份和本机预览，120 秒内输入 YES 并回车才会发送一次摘要。直接回车拒绝，关闭窗口取消等待。已发出的报告无法撤回。摘要包含 Windows 构建号、PiuLink Host 版本、串流服务状态及显示恢复和启动日志末尾各 32 KiB 的错误关键词行数。计数可能来自历史记录，不能单独判定当前故障。中继可以读取摘要，工具不上传日志正文、不执行远程命令、不控制桌面。再次诊断需重新运行并授权。

### PiuLink Files 文件收发内测版

PiuLink-Files.exe 是独立的 Windows 文件工具。阅读提示后勾选同意，主要用于通过可信客服提供的 HTTPS 直链下载补丁。链接不能跳转，需另存为新文件，工具不会自动执行。回传时仅复制手选文件至双方已有的共享目录，请先核对共享成员并单独确认同步结果。没有共享目录就无法通过此工具回传。它不连接 Assist 中继、不申请管理员权限、不提供远程终端。
