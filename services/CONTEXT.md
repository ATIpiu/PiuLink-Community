# Module Context

上级上下文：../AGENTS.md

维护规则：
修改本文件后，必须检查上级上下文中对本模块的职责、路径、边界和引用是否仍然准确。
如果仍然准确，不修改上级；如果已经失真，只修改受影响部分，并继续向上检查直到根 AGENTS.md。

## 模块职责

维护 PiuLink 服务端组件（公网直连打洞信令、脱敏诊断收集）并衔接远程协助排障工具链。

## 关键目录与入口

- `rendezvous/`：Go 编写的直连打洞、短期 ICE 信令、双端口 STUN（UDP 3478/3479）及 WebRTC 网页会话中转服务 → [README](rendezvous/README.md)
- `diagnostics/`：Rust 编写的诊断报告接收服务（systemd socket + Caddy 反代，`src/main.rs`、`install.sh`、`reports.py`）
- 关联目录 [assist/](../assist/README.md)：远程协助客户端与终端交接工具（`mc-shell.js`、`client-rust/`、`client-linux/`、`client-macos/`）

## 局部规则与边界

- `rendezvous` 主职责为地址登记与短期信令交换；可选启用 `PIULINK_TCP_RELAY_ADDR` 抗 UDP QoS 外层 TCP 透明帧转发（由 `leaseId + ticket` 常量时间校验配对，零明文凭据落盘）。打洞成功会话不落盘，失败审计日志严禁记录 `ticket`、`key`、`proof`、`cert`、`fingerprint` 等敏感凭据。
- 诊断上传与远程协助必须在用户明确授权下执行，原始诊断与私钥留在私有运维范围。
- 客户端侧隧道实现归 [engines/rust/tunnel/](../engines/rust/tunnel/README.md)，不在此目录维护。

## 局部命令

```sh
# rendezvous 测试与构建
cd services/rendezvous && go test ./... && go build -trimpath -o server .

# diagnostics 构建检查
cargo check --manifest-path services/diagnostics/Cargo.toml
```

## 下一级上下文

- 自建打洞部署与日志字段：[rendezvous/README.md](rendezvous/README.md)
- 诊断排查流程：[skills/piulink-diagnose/SKILL.md](../skills/piulink-diagnose/SKILL.md)
- 远程协助调试：[skills/piulink-remote-debug/SKILL.md](../skills/piulink-remote-debug/SKILL.md)
