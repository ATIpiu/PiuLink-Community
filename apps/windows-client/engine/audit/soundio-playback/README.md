# Windows 客户端 libsoundio 备用播放

Rust 负责声道布局评分、5.1 和 7.1 声道映射、环形缓冲容量与帧对齐、设备回调写入预算、样本复制和缺帧补静音。libsoundio 继续提供 WASAPI 流、设备通知、环形缓冲原语和写入接口。Rust 在无有效声道时填静音，在设备返回零帧时释放写入后退出回调。不可恢复的写入错误交给既有音频设备重建流程。

## 差分回放

```powershell
python apps/windows-client/engine/audit/soundio-playback/verify.py --source $pinnedQt --cxx $gpp --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir
```

脚本直接从固定 Moonlight Qt 源码读取布局、缓冲运算和写回调。52 条 RustAnything 回放对比布局分数、消费字节数、设备调用次数及合成 PCM 的哈希，覆盖立体声、5.1、7.1、声道换序、缓冲不足、设备分批写入、零容量和读写失败。Rust 单元测试还覆盖无效声道和设备在开始写入后返回零帧。

## 原配对客户端实播

独立 Host 沿用原 Windows 配对，测试构建指定从虚拟声卡做 WASAPI 回环采集，客户端强制走 libsoundio 的 WASAPI 路径，播放到物理扬声器。测试从物理扬声器的 Windows 回环端读取 48 kHz 立体声 PCM。左声道 719 Hz 与右声道 1193 Hz 分别注入，中间插入静音。两个端点分开，避免回授。

原客户端一次、候选客户端首次和重连合计三次，每次两个声道都检出各 11 个 100 ms 标记窗口，顺序一致。三个会话视频呈现分别为 59.9、60.0 和 59.9 FPS，断开后 Host 都回到空闲。物理 5.1/7.1 扬声器和设备热切换仍需实机验收。
