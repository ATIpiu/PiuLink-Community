# Windows 调用点补查

## 轮转迭代器

在应用 PiuLink 补丁的 Sunshine 源码中，`src/round_robin.h` 的唯一外部派生类是 `src/platform/linux/kmsgrab.cpp:247` 的 DRM Plane 迭代器。`src/platform/linux/wayland.cpp:22` 包含该头文件。`cmake/compile_definitions/linux.cmake:101,226` 将两个源文件分别列入 Linux KMS 和 Wayland 构建。`cmake/compile_definitions/common.cmake:117` 的公共文件列表登记了头文件。Windows 没有独立或间接的包含点，也没有实例化这些模板的调用。源码清单中的 27 个定义按 Windows 目标范围排除。

核查从固定源码根目录搜索头文件名、名称空间、两个类型和工厂。固定源码修订和补丁清单见[审计首页](README.md)。

```powershell
git grep -n -E 'round_robin[.]h|make_round_robin|round_robin_util|it_wrap_t' -- ':!src/round_robin.h'
```

## 音频样本队列和分片

原版 `src/audio.cpp` 的采集、编码和包发送通过队列解耦。Rust 的 WASAPI、Opus、分片和 UDP 发送路径由同一个音频工作线程顺序执行。音频分片用固定数组索引替换了旧 `buffer_t` 指针表的索引。队列产消、满载时处理、有限等待和停止唤醒仍按各自调用点验收。已找到读写路径的通用函数更新在 [1,161 条核验表](luna-native-function-audit.csv)。

编码队列的容量、正常消费、超时、满载及管道关闭证据见 [Windows 编码队列验证](queue-pressure/README.md)。Windows 手柄反馈的原版 `peek()` 后接 `pop()`，Rust 在单次 `try_recv()` 中检查并取值。其他调用点仍按对应子系统核对。

## Windows DNS-SD 完成通知

固定源码里 `alarm_raw_t` 或其别名的外部调用只出现在 Linux 音频和 Windows mDNS。Windows 构建包含 `src/platform/windows/publish.cpp`。该文件构造一个独立 alarm，注册 `DnsServiceRegister` 或 `DnsServiceDeRegister` 的回调，回调以左值调用 `ring`，主流程调用无参 `wait()` 后读取非 const `status()`。

Rust `mdns::submit` 对每次注册或移除构造独立的回调上下文和完成信道。原生回调向接收者移交 SDK 状态和服务实例。接收端有明确超时并处理停止与晚到回调。四条有调用的定义对应这里的 Rust 替代路径。右值重载、带谓词的等待、限时及截止时间重载、const 读取与 reset 没有 Windows 调用，八条定义按 Windows 范围排除。

在本机 Windows DNS-SD 上复跑 3 项测试，覆盖发布、解析、移除，以及取消后晚到回调和忽略回环地址。详见 [mDNS 验证](mdns/README.md)。

```powershell
git grep -n -E '\balarm_(raw_)?t\b|\bmake_alarm\b' -- ':!src/thread_safe.h'
cargo test --locked --release --bin piulink-stream-host mdns -- --include-ignored
```

## 任务池和线程池

固定源码的 Windows 入口在 `src/main.cpp:297` 启动全局任务池，在 430–431 行停止并等待。生产调用集中在共用输入、Windows 触控与手柄、DDA 首帧和退出监控。Rust 把即时输入交给 `SessionInput`，把控制器命令交给手柄线程，把键盘连发、鼠标释放和触控刷新交给各自会话的状态机。DDA 首帧唤醒由采集助手处理。原版延时任务的返回 future 没有 Windows 调用方消费。

27 个定义定位到这些调用方。其中六个重载在 Windows 路径没有调用，包括两个移动操作、指定 ID 的延迟和弹出操作、带数量的线程池构造，以及线程池的 pair 提交重载。绝对鼠标的 41 条比较和沙盒窗口实际投递见[输入验证](input-policy/README.md#绝对鼠标长按)。高负载下的计时、DS4 重发、手柄 Back 键长按和触控刷新仍需验证。原版 `src/stream.cpp:1992–2025` 中退出卡死 10 秒触发工作进程恢复的行为还待接入。

## Windows 平台接口

21 个接口或定义均已核对。捕获帧、COM 资源、默认输入和网络缓冲区由 Rust 所有权与有类型切片管理。NVENC 已有 D3D11 纹理注册。代码中 AMF 和 QSV 的 FFmpeg 路径使用 CPU 帧。当前打包的 FFmpeg 还缺少这两个编码后端。原版 D3D11 硬件帧交接和 QSV 多线程保护仍待迁移。QSV 的 4:4:4 限制和 AMF 驱动版本限制已接入编码探测，192 条 RustAnything 对照覆盖版本和像素格式边界。IPv6 UDP 分段已通过 Windows 沙盒套接字，对应的真实串流、AMD 与 Intel 编码、HDR 元数据字段范围仍需分别核验。逐条处理见[核验表](luna-native-function-audit.csv)。

## 串流和配对的字节转换

Windows 的旧凭据格式把摘要字节反序后编码成大写十六进制。Rust 的 `admin_password.rs` 保留该顺序和字母大小写。媒体密钥、配对挑战和证书保持原字节顺序。配对传输允许大小写两种十六进制表示。鼠标坐标、滚轮与控制序列在 Rust 中由定宽整数的字节转换读取。

[RustAnything 回放](verify-wire-utilities.py)从固定 Sunshine 的 `src/utility.h` 提取转换函数。133 条不同输入比对覆盖 16 字节密钥、变长字节串、旧凭据顺序、网络有符号短整数和小端控制整数。四个畸形密钥单独验证 Rust 拒绝。结构内存和可选值转换仍按各自调用方核对。
