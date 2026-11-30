# Windows 客户端会话启动与清理

Rust 管理从平台初始化到输入通道启动的 11 个阶段，负责阶段通知的顺序、失败时保留最近完成的阶段，以及关闭时逆序清理。音视频、输入、RTSP 和套接字的原生入口通过回调调用。启动成功仍在输入通道就绪后发送原有的唤醒事件。

Rust 同时接管备用 RTSP 端口的重试时机、标准端口的探测顺序，以及自动模式下 LAN、远程 IPv4、IPv6 和 NAT64 的媒体包大小规则。Qt 仍负责认证前的界面动作、用户提示和异步传输终止后的界面清理。

## 差分回放

```powershell
python apps/windows-client/engine/audit/connection-lifecycle/verify.py --source $pinnedQt --cxx $gpp --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir
```

39 条 RustAnything 回放使用固定版本的原版 `Connection.c`，逐个比较开始、成功或失败通知、清理次序、阻断后再次启动、端口探测和包大小。回放覆盖所有可以返回错误的原生启动阶段。回放中的 IPv6 和 NAT64 使用受控地址分类输入。

## 原配对实播

独立本机 Host 凭已有配对完成会话授权，对第一条已加密 RTSP `ANNOUNCE` 返回 461，并撤销这次尝试的 Host 会话。迁移前后的接收端均显示协商失败，完成音频和平台清理，且未启动视频渲染。随后用同一配对连两次，每次正常断开，Host 都回到空闲。测试条件为 720p HEVC、60 FPS 请求、8 Mbps。

| 接收端 | 失败后重试接收 / 呈现 FPS | 正常断开后再次连接接收 / 呈现 FPS |
| --- | ---: | ---: |
| 6.1.0-piulink.17 | 60.1 / 59.9 | 60.0 / 59.7 |
| 6.1.0-piulink.18 | 60.0 / 59.8 | 60.2 / 59.8 |

实播按次启动客户端进程，同进程回滚后重新启动由行为回放覆盖。公网打洞和已经播放时的突发断网仍需专项实测。
