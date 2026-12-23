# 自建 PiuLink 打洞服务

这台服务器负责登记 Host 地址、交换短期 ICE 信令和响应 STUN Binding。串流建立后，画面、声音和输入直接在两台设备间传输。当前协议没有 TURN 中继；两端没有可用的直连路径时，连接会失败。

准备一台装有 systemd、Caddy、Python 3、curl 和 Go 1.22 或更新版本的 Linux 服务器。将自己的域名解析到 VPS，允许入站 TCP 443、UDP 3478 和 UDP 3479（STUN 主端口与备用双端口 NAT 探测端口）。使用 Caddy 的 HTTP 证书验证时，还需要开放 TCP 80。使用自定义 HTTPS 端口时，在下面的地址和防火墙中均指定该端口。

在本目录构建并安装。将示例域名换成自己的域名。

```sh
go test ./...
go build -trimpath -o server .
sudo env PIULINK_PUBLIC_URL=https://connect.example.org sh install.sh
systemctl status piulink-rendezvous
curl -fsS https://connect.example.org/piulink/join
```

在 Windows Host 的「连接信息 → 邀请设置」填写 `https://connect.example.org/piulink/`。如已有邀请，先关闭该邀请，再保存新服务地址并生成新链接。客户端粘贴完整链接即可选择同一台服务器。默认服务此前发出的活动邀请可继续使用。自建服务使用该域名的 UDP 3478 与 UDP 3479 做双端口 STUN 探测。

### 用浏览器连接 Windows Host

在 Windows Host 的「连接信息 → 网页访问」点击「开启网页访问」，再将网页链接发给对方。浏览器点击「请求连接」，双方核对六位确认码，Host 点击「允许控制」。网页可以查看主显示器，支持点击、拖动、滚轮、常用按键和中文输入。网页链接可在 10 分钟内发起一次访问，Host 和浏览器都能断开。再次连接需生成新链接。键盘、鼠标和桌面画面通过加密的 WebRTC 数据通道直传。

自建服务使用同一个 HTTPS 站点提供 `/piulink/web` 和 `/piulink/web.js`，并在 `/piulink/web/v1/host` 和 `/piulink/web/v1/connect` 交换限长的 SDP。请使用本目录匹配的 `server` 和 `routes.caddy`。网页邀请的会话密钥放在 URL 的片段中，用于校验协商内容。网页代码由所选服务提供，因此应选择可信服务或自建。两端找不到直连路径时，可在自己的 Tailscale 网络中使用原生客户端。

### 原生客户端邀请与配对

原生客户端的直连邀请可重复使用。请只分享给信任的人。服务运营者能看到两端的网络地址，首次配对需要 Host 确认，已配对设备可凭已保存的证书再次连接。关闭邀请会停止本机处理新的打洞请求，并结束由它维护的会话。要移除设备权限，还需在 Host 中移除配对。

安装器备份现有 Caddy 配置、服务文件和二进制，再校验配置并检查 HTTPS；失败时回滚。登记和打洞票据只保存在服务端内存中，重启后由在线 Host 自动重新登记。

### 打洞失败诊断日志（JSONL，仅留 7 天）

服务端**只记录打洞失败/超时/未加入等非成功会话的关键排障信息，打洞成功直接放过不落盘**（严禁记录 `ticket`、`key`、`proof`、`cert`、`wrapped`、`fingerprint` 等敏感凭据）。

环境变量：

- `PIULINK_PUNCH_LOG_PATH`：配置后按 UTC 日期切分 JSONL 文件（例如 `/var/log/piulink-rendezvous/punch-audit-2026-12-16.jsonl`），**自动清理超过 7 天的历史日志文件**；单日文件超过 20 MiB 自动轮转为 `.1`。`piulink-rendezvous.service` 默认启用 `/var/log/piulink-rendezvous/punch-audit.jsonl`。同时每 10 分钟在同目录写入不含任何 IP/凭据的聚合统计文件 `punch-stats-YYYY-MM-DD.jsonl`（按 `proto`、NAT 组合、`winPath`、阶段汇总成功/失败/取消/过期计数，同样保留 7 天，可用 `PIULINK_PUNCH_STATS_PATH` 自定义路径）。
- `PIULINK_PUNCH_LOG_FULL_IP`：默认脱敏为 IPv4 `/24` 或 IPv6 `/48` 前缀；设为 `1` 时记录完整出口 IP（仅建议短期排障开启）。

核心字段说明：

| 字段 | 说明 |
| --- | --- |
| `ts` / `callId` / `proto` | 失败时间（RFC3339）、短会话 ID（12 位）、协议版本（`v3` / `v2` / `mixed` / `none`） |
| `outcome` / `reason` / `detail` | 失败类型（`failed` / `host_never_joined` / `v3_expired_no_report` 等）、失败原因与简短详情 |
| `stage` / `modes` / `ms` | 停留阶段、已尝试策略（`predict_delta` / `dual_predict` / `birthday_spray`）与耗时（ms） |
| `sameIp` / `same24` | 两端是否同公网出口 IP、是否同公网 IPv4 `/24` 网段（识别校园网同出口/多出口） |
| `client` / `host` | 双方关键网络画像：`ip`、`notJoined`、`rttMs`、`nat`、`delta`、`pool`、`v6`、`upnp`、`cands`（`lan4`/`upnp4`/`srflx4`/`v6`）、`priv`（`10.x`/`172.16.x`/`192.168.x`/`100.64.x`） |

常用 `jq` 统计示例：

```sh
# 1. 按 NAT 组合统计最近 7 天失败分布
jq -s '
  group_by([(.client.nat // "unknown"), (.host.nat // "unknown")])
  | map({pair: (.[0].client.nat // "unknown") + " -> " + (.[0].host.nat // "unknown"), fails: length})
  | sort_by(-.fails)
' /var/log/piulink-rendezvous/punch-audit-*.jsonl

# 2. 按失败原因排行
jq -s '
  group_by([.outcome, (.reason // "")])
  | map({outcome: .[0].outcome, reason: (.[0].reason // ""), count: length})
  | sort_by(-.count)
' /var/log/piulink-rendezvous/punch-audit-*.jsonl

# 3. 筛选疑似校园网/CGNAT（含 10.x / 100.64.x 或同公网 /24）的失败样本
jq 'select(
  .same24 == true or
  ((.client.priv // []) | index("10.x") or index("100.64.x")) or
  ((.host.priv // []) | index("10.x") or index("100.64.x"))
) | {ts, callId, outcome, reason, sameIp, same24, modes, cNat: .client.nat, hNat: .host.nat}' \
  /var/log/piulink-rendezvous/punch-audit-*.jsonl
```
