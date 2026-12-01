# Windows 客户端画面调度

Windows Qt 接收端通过 Rust 静态库维护解码后等待 VSync 和等待渲染的两条队列。Rust 管理每队列四帧的上限、先进先出的淘汰顺序、500 毫秒深度历史、积压丢帧阈值以及 VSync 等待的 3 毫秒余量。Qt/SDL 负责线程和窗口，D3D 负责 VSync 和呈现，FFmpeg 负责帧内存及解码。

迁移保留正常队列调度，并处理了两个边界条件。极低的帧率仍保留一个历史样本。退出会话时用原队列互斥锁同步停止与唤醒，空队列被唤醒时返回等待。

## 差分回放

```powershell
python apps/windows-client/engine/audit/frame-pacer/verify.py --source $pinnedQt --cxx $gpp --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir
```

脚本从固定 Moonlight Qt 提交提取 Windows 的阈值、等待计算和入队淘汰原代码。144 条 RustAnything 回放比较每次操作的队列深度、出队顺序、积压丢帧目标和退出时的清空顺序。回放覆盖 24、60、120 FPS，50、60、120、144 Hz 显示器，以及正常、间歇积压、持续积压和无缓冲渲染。

## 原配对客户端实播

用已配对的 Windows 客户端连接隔离的回环 Host，播放 720p HEVC、60 FPS 请求、8 Mbps 视频。每次约六秒，客户端在 160 Hz 显示器上使用窗口模式。三次均显示真实桌面、正常退出并使隔离 Host 回到空闲。

| 客户端 | 接收 FPS | 渲染 FPS | 网络丢帧 | 调度丢帧 |
| --- | ---: | ---: | ---: | ---: |
| 已安装版本的副本，开启 VSync 调度 | 60.0 | 60.0 | 0.00% | 0.00% |
| Rust 画面队列，开启 VSync 调度 | 60.0 | 59.9 | 0.00% | 0.28% |
| Rust 画面队列，关闭 VSync 调度 | 60.0 | 60.0 | 0.00% | 0.00% |

正式套件未替换。公网打洞直连、高码率 4K 长时间播放和其他显示器刷新率仍需实播。
