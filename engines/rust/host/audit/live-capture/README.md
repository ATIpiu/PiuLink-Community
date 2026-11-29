# Windows 会话内切换采集显示器

配对客户端通过 Windows Host 的显示控制服务发起切屏。Host 复核当前会话的设备证书指纹及显示租约，再由本机管理接口将目标显示器交给 Rust 引擎。新采集器在原采集器继续发送时启动。媒体线程用原视频序列发送新屏的第一个关键帧，更新输入坐标系，然后确认请求。音频和控制连接继续使用原会话。

重复选择当前目标可直接确认。同时提交两个切屏请求时，正在进行的请求保留所有权。目标消失、编码器启动失败或四秒期限到达时，未提交的新采集器退出。切屏后会重新映射最后一个绝对指针位置，避免客户端省略重复坐标时，下一次点击落到旧屏。最近一次移动来自相对鼠标时，Host 保留本地指针位置。

## RustAnything 复现

在 Windows x64 上使用 Visual Studio C++ 工具与 CMake 执行。选择尚未使用的录制目录。

```powershell
python record.py --source $patchedSunshine --output $recording --rust-anything $rustAnything
python replay.py --recording $recording --rust-anything $rustAnything
```

录制端编译修改版 Sunshine 的 `nvhttp::switch_live_capture` 和 `video::live_capture_t`。模拟采集线程确认可用显示器并拒绝不可用目标。回放端逐个调用真实 Rust 会话的 `POST /api/piulink/prepared`。单个回放需要一个正在播放的隔离配对会话、两个活动显示器、本机 QA 管理账号 `qa` 和以下环境变量。口令和会话信息只传给测试进程。

| 环境变量 | 内容 |
| --- | --- |
| `PIULINK_TEST_ADMIN_PORT`、`PIULINK_TEST_CERT`、`PIULINK_TEST_PASSWORD` | 隔离管理接口端口、用于校验该端点的证书文件和临时口令 |
| `PIULINK_TEST_LEASE`、`PIULINK_TEST_OWNER` | 当前播放会话的租约 ID 和已配对设备的证书指纹 |
| `PIULINK_TEST_PRIMARY`、`PIULINK_TEST_SECONDARY` | 安装版引擎枚举的两个显示器 ID |

12 个用例覆盖当前或过期的租约、正确或不同的设备指纹，以及两个可用屏幕和一个无效输出。它们独立验证管理接口的响应。像素、故障后的画面与绝对指针落点通过单独的实播试验核对。

## Windows 安装版 0.2.185.28 实播

Windows 原配对接收器使用安装版引擎在隔离端口播放。12 个 RustAnything 用例全部匹配。不同屏幕间切换时，接收器窗口采样在请求后 421–454 毫秒显示目标屏幕。模拟新编码器启动失败时，原屏幕继续播放，重试成功。整次会话只有一次 RTSP PLAY。

原配对 M367FC 通过局域网连接安装的 Host，主副屏来回切换四次。从开始滑动到平板录像首次显示目标屏幕为 577–691 毫秒。四次在平板同一点点击，Windows 物理指针都与目标屏幕预期坐标相符。断开后从原卡片重连，855 毫秒显示主屏，最后断开后活动流和当前应用均为零。这次实播验证了切屏和绝对指针，未对 HDR 曝光或长时间丢帧作结论。
