# Windows NVIDIA 应用档案和旧设置恢复

已安装 Rust Host 启动时读取旧配置的 `nvenc_latency_over_power`，默认启用。原版用一个应用档案关联 `PiuLink.Engine.exe`。Rust 使用独立的 `PiuLink Rust Stream` 档案，关联 `piulink-stream-host.exe` 和 `piulink-dxgi-sdr.exe`。开启时设置该档案的 `PREFERRED_PSTATE` 为最高性能，关闭时只移除该档案的本地覆盖，继承值交给驱动处理。SDK 读取时报出未预期的错误则放弃本次写入。应用档案失败时，Host 会继续启动并记录 SDK 状态。

DRS 只从 Windows System32 加载 NVIDIA 驱动 DLL。SDK 固定版本为 `9b181ea572f680327fe01a14a0f1f41c78034104`，与原版源码引用相同。用 C++ 编译固定头文件核对了三个结构大小和两个字段偏移，Rust 也在编译期检查这些值。[NVIDIA DRS 接口](https://docs.nvidia.com/nvapi/group__drsapi.html)

保留原维护命令 `--restore-nvprefs-undo`。命令从 Windows 的 ProgramData 目录打开旧 `Sunshine/nvprefs_undo.json`。它只在驱动基准档案仍保留旧 Host 写入的本地值时恢复记录里的值。读取与处理期间均独占旧文件，驱动保存成功或确认无需修改后才移除记录。格式有误或保存失败时保留记录，供查明后重试。

## 验证

- RustAnything 5.0.2 编译固定源码中的高性能与恢复决策分支，注入模拟 SDK 回执。与真实 Rust 策略 **18/18** 一致。用例覆盖开关、缺失、继承、本地不同值、恢复旧值、移除覆盖和用户已修改的值。
- 真实 Windows NVIDIA 驱动创建了含两个测试程序名的独立档案。开启、重开 DRS 会话读回、重复开启、关闭、删除并确认档案消失均通过。基准档案的 OpenGL 设置在测试前后相同。
- 恢复文件测试覆盖 JSON 旧格式、缺字段、重复字段、越界值、超大、独占冲突、多硬链接及模拟驱动失败。另用本机实际旧恢复文件与 NVIDIA DRS 做只读核对，旧记录解析结果为可移除原版覆盖，文件字节与全局设置保持原样。
- 新构建的隔离 Host 以原配对 Windows 客户端完成 WGC/NVENC HEVC 桌面实播。客户端启动后 1.864 秒显示首帧，实测 60.0 FPS，两次灰阶变化通过。应用档案写入使用上述独立驱动测试。

全局 `nvenc_opengl_vulkan_on_dxgi` 的自动写入、写前恢复记录以及服务退出和崩溃后的自动恢复仍待接入。正式安装服务启动、实际基准档案恢复和平板实播也待验收。

```powershell
python audit/nvprefs/verify.py --source $sunshine --cxx $cxx --cargo $cargo --rust-anything $rustAnything --output $scratch
cargo test --locked --release --bin piulink-stream-host nvprefs -- --include-ignored --test-threads=1
```
