# Windows 串流手柄

Host 从已配对会话的加密控制信道读取手柄到达、状态、触控板、传感器和电池报文。Rust 读取旧配置的 `controller`、`gamepad`、`motion_as_ds4`、`touchpad_as_ds4`、`ds4_back_as_touchpad_click` 和 `back_button_timeout`。手柄通过 Rust 的 `vigem-rust` 绑定与已安装的 Windows ViGEmBus 驱动通信。设备分配、报告发送和驱动反馈在独立线程处理，会话退出时收回虚拟手柄。

## 原版差分

从 Host 包构建 `cargo build --locked --release --example gamepad-replay`。传入应用过 PiuLink 补丁的 Sunshine 源码、MinGW x64 C++ 编译器、候选 EXE 和 RustAnything，运行以下命令。

```powershell
python audit/gamepad/verify.py --source $sunshine --cxx $cxx --candidate $candidate --rust-anything $rustAnything --output $work
```

该脚本编译原版 Windows 代码中的 Xbox 和 DS4 报告生成函数，用相同的手柄状态报文比较按钮、摇杆、扳机和传感器值。320 项录制与回放全部一致。差分覆盖正负边界、相反方向、Guide、MISC、手动 DS4 Back 键和陀螺仪饱和。Rust 跳过非有限的传感器值、忽略范围外的电量百分比，并保留触点序号最高位的释放语义。

## 真机驱动

在 Windows 安装 ViGEmBus 后，运行以下命令。

```powershell
cargo test --locked --release --bin piulink-stream-host vi_gem_roundtrip_and_session_cleanup -- --ignored --nocapture
python audit/gamepad/verify_device.py $candidate $resultJson
```

Xbox 用例通过 Windows XInput 读取按键、两个扳机和四个轴，并用 XInput 发起双马达震动与停止，检查返回到 Rust 的客户端槽位和强度。测试显式拔除与会话销毁时的回收。DS4 用例用已安装 Windows Client 的 SDL2 读取交叉键、摇杆、触控板和陀螺仪，再经真实虚拟 USB 设备验证震动与 RGB 灯光返回，最后确认按键、触控释放和设备拔除。物理手柄的马达和灯光执行情况需要另行验收。

Windows 套件 0.2.185.40 就地升级保留 8 个配对。原配对平板在局域网打开桌面后，通过 Android uinput 生成 Xbox 输入。Windows 观察到 A 和左摇杆 +23999、B 和左摇杆 −23998、归零和设备拔除。第二次在 A 仍按下时断开串流，Windows 收回设备。两次均回到零活动串流。原配对 Windows 客户端也用已安装的 Host 二进制在隔离端口播放 HEVC HDR。

平板两次成功连接分别为 5.571 和 5.366 秒。RTSP 本身为 40 和 35 毫秒。平板在 HDR 通知后重配 AV1 解码器，重配开始到首次渲染约 4.3 秒。硬件手柄验收的输入均在首帧后发出。
