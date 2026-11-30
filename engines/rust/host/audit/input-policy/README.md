# Windows 键鼠开关与滚轮

Windows Host 在建立会话时读取 `keyboard`、`mouse` 和 `high_resolution_scrolling`，默认沿用 Sunshine 的开启状态。关闭键盘会拦截按键和 Unicode 文本。关闭鼠标会拦截相对及绝对移动、鼠标按键、两个滚轮轴、触控和笔。手柄和视频控制仍使用各自的配置与认证路径。

高精度滚轮逐包保留有符号码值。关闭高精度后，垂直和水平轴各自保存不足一格的余量，每格为 Win32 的 120。断开会话时丢弃滚轮余量，并释放此前实际按下的键和按钮。

## 固定版本对照与桌面验收

RustAnything 5.0.2 直接编译锁定 Sunshine 源码的两条完整滚轮处理器，另提取键盘、Unicode、三类鼠标事件、触控和笔处理器开头的开关分支。96 条记录全部通过。用例覆盖三个开关的全部组合、轴间独立、正负抵消、完整格边界、零值和整数边界，以及重新建立会话。

```powershell
python verify.py --source PATCHED_SUNSHINE --cxx CL.EXE --rustc RUSTC.EXE --rust-anything RUST-ANYTHING.EXE --output SCRATCH
cargo test --release --locked --bin piulink-stream-host configured_encrypted_input_reaches_only_enabled_windows_controls -- --ignored
```

Windows 隔离窗口使用现有 Host 的加密控制包入口和原生 `SendInput`。关闭键鼠时窗口没有收到对应事件。默认模式收到键盘、Unicode 文本、鼠标按下和抬起，以及两轴的高精度滚轮。低精度模式分别将两轴积累到有符号的 120，重新连接没有继承余量。测试退出后恢复原鼠标位置和窗口焦点。

已有配对的 Windows 客户端另用同一 Rust Host 构建实播了两轮。默认配置和关闭键鼠配置分别在启动接收进程后 1.836 秒和 2.278 秒显示首帧。两轮各验证了后续两次桌面灰阶切换，断开都回到空闲。每轮均先验证无显示租约的启动拒绝。实播使用隔离回环端口。

本轮差分覆盖输入开关和滚轮。按键映射、扫描码优先、长按重发和组合快捷键仍需逐项核对。
