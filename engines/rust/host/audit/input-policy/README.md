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

## 键位映射与重复

Windows Host 读取 `keybindings`、`key_rightalt_to_key_win`、`key_repeat_delay` 和 `key_repeat_frequency`。键位列表保留原版的 Shift、Ctrl、Alt 默认映射和首条匹配优先级，并接受文档示例中的十进制和十六进制写法。无效列表保留默认值。按键和报文标志共同识别按下状态，重复按下报文及不匹配的释放报文不产生新按键。断开会话会释放映射后的键。

按键报文请求的 Shift、Ctrl、Alt 会在需要时临时补齐，并和目标键一起提交 Win32。会话继续持有此前实际按下的修饰键。重复使用原默认的 500 毫秒延迟和 24.9 Hz，改用当前媒体循环调度，避免阻塞后集中补发旧事件。按住左右两侧修饰键时，释放任一侧后仍保留另一侧状态。原版切屏及光标快捷键另行验收。

RustAnything 5.0.2 录制了锁定 Sunshine 的按键映射、组合修饰键、按键标志和重发处理，通过固定时钟和 Windows 输入事件桩与 Rust 会话状态对比，72 个轨迹全部通过。带真实 Windows 窗口的加密输入测试还验证了 F23→F24、Shift 顺序、按键重复与断开释放。开启映射的候选 Host 使用原配对 Windows 客户端在隔离回环会话显示桌面，2.076 秒看到首个灰阶标记，后续两次灰阶变化均匹配。候选未替换已安装的 Windows Host。

## Windows 扫描码

标准化键码按 GameStream 的固定 US 表投递扫描码。未标准化的键码在启用 `always_send_scancodes` 时查 Windows 当前布局，Win 键、Pause 和无映射项回退到虚拟键。重复和会话清理沿用按下报文的标志，Unicode 输入保持原有路径。

RustAnything 5.0.2 直接对照固定 Sunshine 的 `keyboard_update`，16 轮扫过 256 个键位，对比了 4,096 组 Win32 `INPUT` 字段，全部一致。加密输入通过了真实 Windows 窗口投递测试。原配对 Windows 客户端在隔离会话 1.925 秒显示首个画面标记，通过两次灰阶切换和断开复位。非 US 客户端的实际键盘与桌面切换时的投递恢复仍需验收。

## 输入报文合并

Host 在认证、重放检查和长度验证后，将短输入报文交给会话队列。媒体循环用共享 Rust 合并函数处理鼠标移动、两轴滚轮、手柄状态、触点、笔和传感器。可以跳过同类型的其他触点或设备继续寻找可合并项。不同事件类型、坐标空间变化和按键状态变化各自保留边界。队列最长 32 条，合法视频控制请求和长文本会先清空队列。

RustAnything 回放锁定版本的 29 组非算术报文全部匹配。相对鼠标和两轴滚轮的原版有反向的溢出判断，另用 15 组原版轨迹复现了差异。Rust 在有符号 16 位结果可表示时合并，发生溢出时保留两条报文。仅修正这项判断后的原版参考和 Rust 共 44 组回放全部匹配。

真实 Windows 窗口通过加密链路收到了合并后的 75 单位滚轮，并保留鼠标按下、另一条滚轮和抬起的顺序。76 项 Host 默认测试通过。原配对 Windows 客户端使用本次 Host 在隔离会话 1.917 秒显示首个画面标记，两个灰阶变化匹配，断开后归零。持续高输入速率和物理手柄、触笔组合还需分别验收。
