# Windows Host 显示设备持久状态重置

认证的回环管理 HTTPS 支持 `POST /api/reset-display-device-persistence`。沿用管理接口的来源和 CSRF 校验。缺少文件时返回 `{"status":true}`。当前 Rust 配置目录中若有 `display_device.state`，空闲时以经验证的 Windows 文件句柄将其原子重命名为同目录的 `display_device.state.retired-<UUID>`，保留原始字节。路径由工作进程的当前配置决定，请求无法指定路径。锁定文件、目录、重解析点、多链接文件或正在运行的串流和应用导致 `{"status":false}`。重置与会话启动和重启串行执行，已有显示租约和启动授权继续有效。

固定版 Sunshine 先停止其显示恢复调度，再清除已加载的 `display_device.state`，成功后释放其捕获的音频上下文。Rust 的 Windows 桌面恢复由原生控制层的独立恢复日志管理，串流会话各自管理音频。Windows 原生界面在 Rust 模式下跳过旧引擎目录的 Sunshine 恢复文件检查。Rust 的重置不改动实际显示拓扑、独立的 `transaction.json` 和 `partial-*.json`，也不会读取旧版引擎目录的文件。

## Windows 对照和运行验证

- RustAnything 5.0.2 直接编译固定版 Sunshine 的管理处理函数和重置调度，以及固定 `libdisplaydevice` 的设置管理、持久状态和文件清除实现。经过认证与 CSRF 测试替身、无状态、存在文件和占用文件的 12 个组合，HTTP 状态、布尔结果和活跃路径状态全部匹配，未跳过。候选端也验证了归档字节。认证和 CSRF 的实际接入由独立 HTTPS 测试覆盖。
- 隔离 Host HTTPS 测试共归档 4 份文件。覆盖认证、来源、CSRF、重复请求、文件占用后重试、目录和硬链接拒绝。文件路径参数无法指向独立的旧引擎目录。先后在持有与就绪的租约下重置，原配对测试客户端仍可启动相同租约的桌面会话。应用存续时拒绝重置，取消并恢复空闲后重试成功。前后显示清单相同，隔离目录中的旧引擎文件、原生事务和部分恢复记录逐字节相同。
- 本机 Windows Rust 测试确认归档保留文件。WPF Host 编译通过。隔离客户端只验证了配对启动与会话占用，不发起 RTSP 媒体协商。实机安装服务及 Super Screen 切换仍待验证。

```powershell
python engines/rust/host/audit/reset-display-persistence/verify.py --source <Sunshine源码> --libdisplaydevice <固定子模块> --cxx <g++.exe> --cargo <cargo.exe> --rust-anything <rust-anything.exe> --output <隔离输出目录>
$env:PIULINK_FFMPEG = '<ffmpeg.exe 的绝对路径>'
python engines/rust/host/audit/paired-clients/profile_test.py --host <带访问控制标记的隔离Host.exe> --openssl <openssl.exe> --port <空闲基准端口> --check-reset-display-persistence
```
