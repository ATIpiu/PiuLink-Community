# Windows NVIDIA 应用档案和旧设置恢复

已安装 Rust Host 启动时读取旧配置的 `nvenc_latency_over_power`，默认启用。原版用一个应用档案关联 `PiuLink.Engine.exe`。Rust 使用独立的 `PiuLink Rust Stream` 档案，关联 `piulink-stream-host.exe` 和 `piulink-dxgi-sdr.exe`。开启时设置该档案的 `PREFERRED_PSTATE` 为最高性能，关闭时只移除该档案的本地覆盖，继承值交给驱动处理。SDK 读取时报出未预期的错误则放弃本次写入。应用档案失败时，Host 会继续启动并记录 SDK 状态。

DRS 只从 Windows System32 加载 NVIDIA 驱动 DLL。SDK 固定版本为 `9b181ea572f680327fe01a14a0f1f41c78034104`，与原版源码引用相同。用 C++ 编译固定头文件核对了三个结构大小和两个字段偏移，Rust 也在编译期检查这些值。[NVIDIA DRS 接口](https://docs.nvidia.com/nvapi/group__drsapi.html)

保留原维护命令 `--restore-nvprefs-undo`。命令从 Windows 的 ProgramData 目录打开旧 `Sunshine/nvprefs_undo.json`。它只在驱动基准档案仍保留旧 Host 写入的本地值时恢复记录里的值。读取与处理期间均独占旧文件，驱动保存成功或确认无需修改后才移除记录。格式有误或保存失败时保留记录，供查明后重试。

## 验证

- RustAnything 5.0.2 编译固定源码中的高性能与恢复决策分支，注入模拟 SDK 回执。与真实 Rust 策略 **18/18** 一致。用例覆盖开关、缺失、继承、本地不同值、恢复旧值、移除覆盖和用户已修改的值。
- 真实 Windows NVIDIA 驱动创建了含两个测试程序名的独立档案。开启、重开 DRS 会话读回、重复开启、关闭、删除并确认档案消失均通过。基准档案的 OpenGL 设置在测试前后相同。
- 恢复文件测试覆盖 JSON 旧格式、缺字段、重复字段、越界值、超大、独占冲突、多硬链接及模拟驱动失败。另用本机实际旧恢复文件与 NVIDIA DRS 做只读核对，旧记录解析结果为可移除原版覆盖，文件字节与全局设置保持原样。
- 新构建的隔离 Host 以原配对 Windows 客户端完成 WGC/NVENC HEVC 桌面实播。客户端启动后 1.864 秒显示首帧，实测 60.0 FPS，两次灰阶变化通过。应用档案写入使用上述独立驱动测试。

## 全局 OpenGL/Vulkan 生命周期

已安装 Host 启动时先接管可独占打开的旧恢复记录，再根据 `nvenc_opengl_vulkan_on_dxgi` 决定是否临时改用 DXGI 呈现。默认值沿用原版。需要写入时先序列化并刷盘，再用同目录改名发布记录，禁止覆盖已有记录。仅在重新独占打开且内容一致后才修改驱动。记录沿用 ProgramData 的 Sunshine 路径和旧 JSON 格式，使旧、新进程以相同的共享模式互斥。新记录为本机 Users 增加只读和删除权限，以便下一登录用户恢复。

正常停机和管理重启会在工作进程退出前恢复。同一服务的非正常退出路径在回收旧作业后，使用原用户令牌启动恢复程序。后续工作进程启动也会先尝试处理留下的记录。两次驱动保存均在新 DRS 会话读回后确认。失败保留原记录。如果用户已主动修改设置，保留用户值。如果原值来自继承，恢复时删除覆盖，保留原有继承关系。

- RustAnything 现有 **27 项**对照通过。单独检查了继承值的有意差异，原版把继承值写成下一次恢复的显式值，Rust 恢复时清掉覆盖。
- 在 NVIDIA 驱动的独立测试档案上，以同一个 DXGI 设置 ID 实测了正常完成与进程跳过析构退出后的恢复。两条流程都读回原值，清理测试档案，确认本机基准档案始终保持原样。
- 文件测试覆盖半写记录、已有记录、独占冲突、跨用户恢复所需的文件 ACL、驱动保存失败和用户另改。独立进程测试验证异常退出自动释放文件句柄，供下一进程读取。
- 原配对 Windows 客户端在新隔离 Host 上实播 WGC/NVENC AV1。客户端启动后 1.948 秒显示桌面，60.1 FPS，两次灰阶变化均匹配。

最终 Windows 套件仍需验证真实服务停止与异常退出、整机重启、Windows 跨账户切换及原配对平板实播。本机基准档案和现存的旧恢复记录保持原样。

```powershell
python audit/nvprefs/verify.py --source $sunshine --cxx $cxx --cargo $cargo --rust-anything $rustAnything --output $scratch
cargo test --locked --release --bin piulink-stream-host nvprefs -- --include-ignored --test-threads=1
```
