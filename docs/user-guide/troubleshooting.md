# 常见问题与自助排查手册

## 一、快速定位决策表

| 现象 / 报错字段 | 可能原因 | 建议处理方式 |
| --- | --- | --- |
| **连不上 / 提示主机离线或超时** | 被控端 `PiuLinkRustStream` 服务未启动、设备休眠或防火墙拦截 | 确认被控端已打开「允许连接本机」；Windows 检查 `PiuLinkRustStream` 服务是否运行，并核对两端基础端口（默认 `48989`）。 |
| **弹出授权失败 / `tls` 或 `rejected`** | 连续输错 3 次连接密码、被控端点击了拒绝、或配对证书被撤销 | 核对主机连接密码后重新发起连接，或在被控端「安全与已配对设备」中重新授权。 |
| **PiuLink 串流服务等待启动** | 本机安装了独立版 Sunshine 且占用了相同串流端口 | 在「本机服务与诊断」查看冲突提示；停用或卸载独立 Sunshine 后，PiuLink 会自动启动引擎。 |
| **连接后黑屏 / 断开后虚拟显示器残留** | 无物理信号输出或异常断开导致显示拓扑未还原 | 在被控端运行 `piulink-host displays --json` 查看，并执行 `piulink-host repair-desktop` 恢复桌面。 |
| **有画面但无声音** | 音频输出设备或虚拟声卡未就绪 | 在被控端运行 `piulink-host audio --json` 检查当前活动音频设备。 |
| **P2P 公网直连失败** | 双方处于严格对称型 NAT，或 UDP/STUN/ICE 被防火墙拦截 | 运行 `piulink tunnel --json` 与 `piulink-host tunnel --json` 排查穿透状态；必要时改用 Tailscale 或已知公网地址。 |
| **画面卡顿 / 掉帧** | Wi-Fi 信号波动、码率过高或编码器回退为软编 | 适当降低码率与帧率，优先使用 5GHz Wi-Fi 或有线网络，并确认显卡硬件编码（NVENC/QSV/AMF/VideoToolbox）正常。 |
| **Windows 安装失败报 `0x80070643`** | 安装阶段 `PiuLinkRustStream` 服务启动异常 | 保留安装日志（可用 `/log` 指定路径）及 Windows「系统」事件日志中的 Service Control Manager 记录以便排查。 |
| **播放器报错 `重叠 I/O 操作在进行中 (os error 997)`** | 旧版（`0.2.317` 及更早）在带代理/加速器/WFP 驱动的 Windows 上收包切换阻塞态触发 `WSA_IO_PENDING` | 升级 Windows 整合版至 **`0.2.318+`** 即可修复。 |
| **无显示器被控端报 `Failed to isolate selected display exclusively`** | 旧版（`0.2.317` 及更早）电脑端对无头/单虚拟屏主机仍强制执行独占隔离导致失败 | 升级 Windows 被控端至 **`0.2.318+`** 即可修复。 |
| **开启热点直连后原 Wi-Fi 断线重连** | 单无线网卡（如 MT7902 等）同时充当移动热点与 Wi-Fi 客户端时的硬件/驱动限制 | 建议电脑接入有线网口再开启热点直连，或改用同一局域网 Wi-Fi 直连。 |

---

## 二、Windows 命令行（CLI）只读自助诊断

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

---

## 三、隐私优先的脱敏日志上传

所有 `diagnose` 与 `upload-logs` 载荷均经过严格脱敏，仅包含版本号、粗粒度系统/GPU 信息及事件码白名单，**不包含用户名、主机名、IP 地址、密码、配对密钥或邀请链接**：

```powershell
# 1. 本地预览即将上传的脱敏内容（无网络请求）
& $client upload-logs --dry-run --json --description "简述故障现象"

# 2. 确认无隐私信息后手动授权上传
& $client upload-logs --yes --json --description "简述故障现象"
```
