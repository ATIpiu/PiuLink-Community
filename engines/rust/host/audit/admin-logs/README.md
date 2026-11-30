# Windows Host 管理接口诊断日志

认证后的 IPv4 回环 TLS 请求可通过 `GET /api/logs` 读取当前 Rust 工作进程的诊断。接口返回 HTTP 200、`text/plain` 以及原版的禁止页面嵌入响应头。Rust 管理接口统一使用 `Cache-Control: no-store`，无凭据或错误凭据返回 401。

Rust Host 在内存中保留最新 256 条固定类型事件，记录监听初始化、编码器探测、启动恢复、会话协商、第一帧发送和会话退出。每条记录包括当前进程内经过的毫秒数、级别和固定消息。工作进程退出时丢弃缓冲，重启后从本次启动事件重新记录。原版 Sunshine 的接口读取配置指定的历史文件，Rust 的正文来源改为当前工作进程的结构化事件，持久历史的兼容仍待补齐。事件定义由代码限定，管理请求、会话密钥、配对证书、配置内容和旧日志文件不进入返回正文。

Windows 服务在 Session 0 监督使用交互用户令牌启动的无窗口工作进程。诊断缓冲由该工作进程持有，服务启动及用户会话边界沿用现有实现。

## 对照和运行验证

夹具直接编译固定版 Sunshine 的 `getLogs` 及其日志读取实现。RustAnything 5.0.2 用合成日志比对 HTTP 状态、正文及原版的三项响应头，8 项全部匹配。案例覆盖缺失和空文件、启动、降级、会话成功、协商中止、失败和满缓冲。另向 Rust 缓冲写入 301 条，核对仅保留最后 256 条完整记录。

```powershell
python engines/rust/host/audit/admin-logs/verify.py --source <Sunshine源码> --cxx <g++.exe> --rustc <rustc.exe> --rust-anything <rust-anything.exe> --output <隔离输出目录>
```

隔离运行使用临时用户数据目录、证书、配对、管理凭据和监听端口。测试核对实际启动和编码器探测事件、空和错误凭据、无缓存与禁止嵌入头，以及配对串流 HTTPS 端口的协议级 404。合成旧日志、自定义配置字段、带路径的查询参数和管理凭据均未进入输出。

组合日志和 CSRF 后，使用已有 Windows 配对身份连接隔离的 WGC Host。加入 IPv6 UPnP 后复测，共两轮。无显示租约的启动被拒绝并保持空闲。获得租约后，接收窗口分别在启动接收程序约 3.0 秒和 1.9 秒后显示首个实测灰阶，每轮都匹配随后两次切换。断开后 Host 恢复空闲。通过固定 Host 证书的管理 HTTPS 确认 RTSP 开始、协商通过、首帧发送和会话结束事件依次出现。实播为该开发分支的同机回环测试。

```powershell
python engines/rust/host/audit/paired-clients/profile_test.py --host <带访问控制标记的隔离Host.exe> --openssl <openssl.exe> --port <空闲基准端口> --check-logs
```
