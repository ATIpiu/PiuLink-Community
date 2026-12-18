# PiuLink Assist 0.1 内测

在本目录执行。用户只需 target/release/PiuLink-Assist.exe。客服在已配置凭据的 Windows 账号下运行 `pwsh -File ./operator.ps1 12345678`，用实际连接码替换示例。其他平台构建 assist-cli 并通过安全凭据管理器注入 ASSIST_KEY。不要分发凭据或把它写入参数。

## 构建和验证

```powershell
cargo build --locked --features client,server
python e2e.py
cargo build --release --locked --features client
python e2e.py --live
```

live 测试需要 ASSIST_KEY，会经生产中继发送一次本机真实摘要。调试版本设置 ASSIST_LOCAL 时使用本机 WS，发布版固定使用 WSS。Linux 构建使用 cargo build --release --locked --features server --bin relay --target x86_64-unknown-linux-musl。CLI 单独构建加 --features client --bin assist-cli。

## 部署与边界

ali-47 的 piulink-assist.service 仅监听回环 5187，Nginx 的 /assist/v1/ 使用现有 IP 证书。检查 /assist/v1/health 和 journalctl -u piulink-assist。install.sh 仅供首次安装，需预置证书及 /root/assist-v01 下的 relay、assist.conf、assist.service，通过标准输入传入 64 位十六进制随机密钥。更换密钥时同步更新服务器 /etc/piulink-assist.env 和本机用户 DPAPI 凭据并重启服务。停用时执行 systemctl disable --now piulink-assist 并移除独立站点配置，nginx -t 通过后重载。

单客服共享凭据，WSS 在 Nginx 终止，中继可读报告。会话只存在内存，匹配即消耗连接码。最多 64 个待匹配会话，每条消息上限 2048 字节。仅记录请求、拒绝、认证失败或转发事件，未实现完整审计。错误行统计匹配 error、failed、错误、失败，缺失值为 null。服务检测使用标准 Windows 安装路径。无远程命令、后台客户端或自动修复。

