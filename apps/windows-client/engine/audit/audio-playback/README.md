# Windows 客户端音频播放控制

Rust 管理音频回调的静音判定、设备恢复重试节奏、恢复后的追帧窗口和默认 SDL 播放队列的等待与丢弃策略。静音设置由窗口线程通过原子变量传给音频线程。Opus 继续负责解码，SDL 继续负责实际设备调用。备用 libsoundio 路径共用恢复节奏，声道映射和回调填充的迁移见 [libsoundio 验证](../soundio-playback/README.md)。

Rust 保留原版的 30 ms 到达队列积压阈值、SDL 播放队列的 10 包判断和 100 次等待上限。输出设备停止后，由常规音频线程最多每 200 个未丢弃的数据包尝试重建。重建成功后按实际初始化耗时丢弃过时音频。Rust 另外处理了恢复窗口截止时间恰好回绕至零的情况。

## 差分回放

```powershell
python apps/windows-client/engine/audit/audio-playback/verify.py --source $pinnedQt --cxx $gpp --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir
```

77 条 RustAnything 回放从固定 Qt 源码提取音频回调判定和完整 SDL 排队函数，对照首次调度、静音、连续重试、时钟回绕、积压边界、设备停止以及实际入队次数。另有 Rust 单元测试覆盖截止时间回绕至零。

## 原配对客户端实播

在独立回环 Host 上沿用 Windows 客户端已有证书和 Host 指纹。Host 通过 WASAPI 采集 48 kHz 立体声，用 Opus 经实际串流发送。客户端通过 SDL 文件输出后端写出解码 PCM。输入依次是左声道 719 Hz、静音、右声道 1193 Hz。

| 接收端 | 次数 | 左 / 右可识别的 100 ms 窗口 | 视频呈现 FPS |
| --- | ---: | ---: | ---: |
| 6.1.0-piulink.15 | 1 | 11 / 10 | 60.1 |
| 6.1.0-piulink.16 | 1 | 11 / 11 | 60.2 |
| 6.1.0-piulink.16 重连 | 1 | 11 / 11 | 60.0 |

三个会话均按顺序识别出左右声道标记、正常断开并恢复空闲。物理输出设备切换后的恢复、环绕声和 libsoundio 播放仍需实机验证。
