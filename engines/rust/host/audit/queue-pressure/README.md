# Windows 编码队列满载与恢复

原版 `safe::queue_t` 在达到容量时清空积压并保存当前包。Windows 的视频线程从这条队列拿编码包，满载时保留下来的包可能依赖被丢弃的帧。原 Rust Host 的三帧同步通道保序，满载时暂停管道读取。

当前 Rust Host 保留三帧容量。满载或发现前面有超出协议大小的编码包时，主动排空旧包并等待可独立解码的关键帧。原生 NVENC 从当前编码器请求关键帧。其他编码路径准备替换编码器，按新关键帧切换。丢弃计数跟随下一帧关键帧传给 GameStream 帧号，已确认的码率回执和最新目标也保留。替换编码器的首帧等待与普通启动同为 3 秒。编码管道结束后，已入队且仍连续的编码包可以发送完，再触发恢复。

## 原版录制与生产回放

RustAnything 5.0.2 录制固定版 `src/thread_safe.h` 的实际模板。正常 FIFO、空队列超时、等待到新数据、停止空队列和唤醒等待者共 5 项，在生产 `src/capture_queue.rs` 上全部回放一致。另存了 8 条原版轨迹，包括 1、2、3、8、32 的容量、满载后的原始输出，以及队列仍有积压时停止。

另有 2 项按现有 Windows 行为核验。一次让队列满载后收到关键帧，确认首先交付关键帧、向帧号补记 4 帧、下一帧继续 FIFO。另一次关闭生产端，确认依次读完剩余帧，再收到断开。脚本在输出目录创建独立运行子目录，报告包含原版与 Rust 的具体输出。

```powershell
python audit/queue-pressure/verify.py --source $sunshine --candidate . --cxx $cxx --rustc $rustc --rust-anything $rustAnything --output $scratch
```

## Windows 验证

- 暂停消费真实 WGC/NVENC 的队列直到满载。HEVC 和 AV1 均丢弃 4 帧。恢复请求到读出新关键帧和相邻帧分别为 61 和 67 毫秒。两组都用全新 FFmpeg 解码器从恢复关键帧起解码两帧。
- 原配对 Windows 接收端连接隔离 Host 实播。两次各只结束测试 Host 的编码子进程。HEVC 在 394 毫秒、AV1 在 354 毫秒重新显示桌面。接收进程和会话持续，各验证了两次灰阶变化及正常断开。
- 单独的正常实播中，HEVC 和 AV1 在客户端启动后的 1.866 和 1.906 秒显示首帧。两路均按 60 FPS 协商并通过两次灰阶变化。本机已安装的 Rust 服务在测试后继续运行。

真机满载测试使用正常的采集管道和发送端队列。客户端实播覆盖编码进程中断，重度网络拥塞、软件编码长时恢复和平板实播仍待验收。

```powershell
cargo test --locked --release --bin piulink-stream-host capture_queue
cargo test --locked --release --bin piulink-stream-host saturated_desktop_capture_resumes_with_an_independent_picture -- --ignored --nocapture
```

## ENet 控制队列中止

每条控制路由继续使用 256 项的有界队列。队列满载时，发送端在接收端取包的同一把锁内记下中止，再关闭该路由。接收端优先报告中止，待消费的旧记录随会话回收。已经取出的记录可以完成，输入处理期间不占用队列锁。媒体线程退出时仍执行已按下的键和鼠标按钮的释放。远端正常断开时，控制记录保持原来的 FIFO 行为。

固定版 Sunshine 在 ENet 服务线程逐条分派控制记录。三项 Rust 内存测试覆盖满载时跳过积压、同端口各路由状态独立、强制关闭，以及正常断开的 FIFO。已按住实际键鼠时的释放仍待设备验收。

```powershell
cargo test --locked --offline --manifest-path engines/rust/host/Cargo.toml --bin piulink-stream-host control_queue_
```
