# Windows 多屏绝对鼠标

安装版 Rust Host 以当前采集输出的 HMONITOR 定位指针。它扣除编码画面的黑边，将坐标映射到虚拟桌面，在同一线程的每显示器 DPI 上下文中发出 Windows 绝对鼠标事件。串流尚未取得目标显示器时，Host 忽略绝对移动。

## RustAnything 回放

在 Windows x64 安装 Visual Studio C++ 工具和 CMake。从该 Host 包运行：

```powershell
python audit/absolute-pointer/verify.py --source $patchedSunshine --rustc $rustcExe --rust-anything $rustAnythingExe --output $outputDir
```

验证脚本编译原版的 `video::make_port`、`input::client_to_touchport`、绝对鼠标包的 `passthrough` 及 Windows `abs_mouse`。它截获原版提交给 Windows 的 INPUT 结构体，并核对虚拟桌面标志。154 个输入覆盖单屏、横排和上下排列、竖屏、画面补边、不同客户端坐标范围、零尺寸以及采集准备前的输入。

112 项与原版完全一致。其余 42 项都在显示器边缘：Windows 将 0–65535 映射到整个虚拟桌面，原版的舍入可把边缘坐标送到相邻屏幕。验证脚本保留原版录制，并用独立计算的显示器首尾像素区间逐项核对这 42 个修正。

## 真机结果

* Windows 左侧副屏的物理位置为 (-2560,379)，尺寸 2560×1440。已安装的 Windows 接收器使用原配对身份和隔离回环授权，显示了副屏的黑、白、黑三次变化。0.2.185.23 把四次指向副屏的移动全部发送到主屏。0.2.185.25 中四次在副屏上首次观测到的位置分别偏离目标 0、1、2、2 个像素。接收器与 Host 共用一个系统光标，光标离开接收窗口后还产生了到画面边缘的移动，因此这组回环证据只用于首次落点。
* 独立硬件测试 `absolute_input_stays_on_the_selected_monitor_including_letterbox_edges` 通过同一 Host 输入包入口在真实副屏移动光标。五个输入包括角点、上下黑边和画面内部。50 毫秒后回读的五个落点全部留在目标屏内，误差最多 1 像素。测试结束恢复光标位置。
* M367FC 的原配对卡经局域网两次连接 0.2.185.25，首帧为 1.129、1.183 秒。通过 Android 系统向串流视图发送触笔点击，使用接收器已有的绝对鼠标回退路径，两次各四个落点在 Windows 主屏上回读的误差均为 1、1、0、0 个像素。此项覆盖指针定位；原生笔压、倾角等独立协议功能仍待移植。两次断开均回到零会话。
* 安装升级保留原主机身份与七个配对。Sunshine 服务和旧引擎 EXE 均已移除。
