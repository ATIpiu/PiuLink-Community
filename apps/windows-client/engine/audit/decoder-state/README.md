# Windows 客户端解码状态

Windows Qt 接收端通过 Rust 等待会话首个 IDR、跟踪送交 FFmpeg 的帧、匹配解码输出的入队时间及 PTS、统计帧号间隙、累计解码失败并判定尺寸变化。FFmpeg 执行编解码 API 调用与帧内存管理，SDL 管理线程、窗口和设备重置事件，Direct3D 管理硬件表面及呈现。

首个 IDR 送入 FFmpeg 成功后才接受普通帧。连续 20 次解码错误触发重置，成功输出清空错误计数。帧号回绕、重复或晚到由 Rust 分别处理，防止丢帧统计溢出。解码线程收到停止信号后跳过下一次输出轮询。

## 差分回放

```powershell
python apps/windows-client/engine/audit/decoder-state/verify.py --source $pinnedQt --cxx $gpp --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir
```

RustAnything 从固定 Moonlight Qt 提交和 PiuLink 分辨率变更补丁录制参考行为。30 条回放覆盖等待首个 IDR、首次送入失败、帧号跳跃、FIFO 时间戳、重置前后的状态和尺寸边界。另有两项 Rust 单元测试验证重复、晚到和 32 位帧号回绕。

## 实播范围

原配对身份在独立 Windows 回环 Host 上使用 720p、60 FPS、8 Mbps 和窗口模式实播。表中帧率来自每次约八秒实播后的客户端汇总。

| 编解码模式 | 迁移前接收 / 呈现 FPS | 迁移后接收 / 呈现 FPS |
| --- | ---: | ---: |
| HEVC 硬解 | 60.0 / 59.9 | 60.0 / 59.9 |
| AV1 硬解 | 60.0 / 59.9 | 60.0 / 60.0 |
| H.264 软解 | 60.0 / 58.5 | 60.0 / 59.3 |

各次连接都能正常断开，回环 Host 回到空闲，测试汇总网络丢帧为 0%。候选接收端另一次试跑的 AV1 与 H.264 呈现帧率分别为 58.8 和 56.2，短程实播仍可见波动。

4K SDR AV1 硬解进行约 15 秒的回环对照，60 FPS 请求、35 Mbps。原版本实测接收 60.0 FPS、呈现 59.9 FPS，Rust 候选版接收 60.6 FPS、呈现 60.0 FPS。两次网络丢帧均为 0%，客户端日志确认使用 D3D11VA。公网打洞、HDR、高码率长时播放和会话内分辨率切换还需实机验证。
