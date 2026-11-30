# Windows 原生触摸和笔

Rust Host 通过已配对会话的加密控制通道接收触摸和笔，按实际采集显示器映射位置。两种输入各有自己的 Windows 虚拟设备。触摸设备维护至多十个触点，并以 50 毫秒间隔刷新仍有效的接触。画面切换、断连和设备失败会清理当前状态。

Windows 提供三项合成指针 API 且配置启用时，RTSP 通告原生触摸和笔。支持现有的 `native_pen_touch` 和 `mouse` 开关。使用 Windows SDK 的指针消息、压力、接触矩形、方向、倾斜和侧键。 [Windows 合成指针 API](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-injectsyntheticpointerinput)

## 差分与恢复

```powershell
python audit/pen-touch/verify.py --source $patchedSunshine --cxx $gpp --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir
```

脚本从 Sunshine 的 Windows 实现提取指针状态和笔倾斜转换。11 条正常事件序列和 130 组笔倾斜及旋转输入全部匹配。Rust 另外忽略没有起始状态的移动，保留结束事件的上次坐标，并在设备拒绝一帧后销毁设备。接触矩形按两个轴在屏幕上的绝对投影计算，避免角度超过 90° 时出现反向矩形。

受控注入验证了第十一个触点触发的整体取消、驱动拒绝后的重建、保持刷新、缺少显示器时释放触点。Windows 本机测试向真实 Rust 输入入口提交经过认证的控制包，并在副屏小窗口实际收到两次触摸按下与释放及持续刷新。笔压、倾斜、侧键和结束会话时的笔释放均已验证。伪造或重放的记录未产生额外按下事件。

```powershell
cargo test --locked --bin piulink-stream-host encrypted_packets_dispatch_touch_and_pen_to_a_real_window -- --ignored --nocapture
```

原配对 Windows 客户端使用开启和关闭原生触摸的配置各完成一次隔离实播。物理平板的触摸和笔经正式安装服务进入 Windows 仍需验收。
