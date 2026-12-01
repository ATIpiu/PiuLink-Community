# Android 源码位置

公开版直接包含 [Android 工程](../../piulink-android/README.md)、[修改的 moonlight-common-c](../../piulink-android/app/src/main/jni/moonlight-core/moonlight-common-c) 和 [enet](../../piulink-android/app/src/main/jni/moonlight-core/moonlight-common-c/enet)。它们在同一版本树中，可以从一次普通 Git 克隆或完整源码 ZIP 构建。Go 直连传输和协议测试使用主工程的 `packages/direct-tunnel/` 和 `contracts/`。

Android 工程源自 Moonlight Android 与 Moonlight Skylark。开发检出采用的原生核心基线为 `50b488b3a20184a9ea4f35a969f106c95079fa96`，公开树包含后续本地集成修改。enet 基线为 `d3a323fc8b9559786ee059205db74e8027c756f7`。各次公开发布以本仓库标签中的实际源码为准。[构建步骤](../../docs/DEVELOPMENT.md) · [上游信息](UPSTREAM.md)

`nonRootRelease` 把流媒体 Rust 静态库链接到 `libmoonlight-core.so`。控制流的手柄震动、独立扳机震动、运动传感器开关、灯光和 HDR 通知由 Rust 判断类型和解析载荷。Rust 也决定哪些相邻通知可以合并。Moonlight C 负责线程和事件队列的调度，Android 使用现有 JNI 回调交给系统。 [Rust 控制反馈](../../engines/rust/integration/wire/android_feedback.rs) · [原生编译配置](../../piulink-android/app/src/main/jni/moonlight-core/Android.mk)

基于 Android 0.3.315 发布源码应用这组变更后，`nonRootRelease` 的四种 ABI 原生库都已链接这三个 Rust 入口。Rust 测试、140 项 Android Java 单元测试和 release lint 通过。正式签名和本次变更的平板实播仍待验收。

控制流接收线程也已把空轮询和断线处理的决策交给 Rust。RustAnything 以原 C 接收循环为基线，对照了 36 组 ENet 返回值、锁操作、读取等待、100 毫秒排空等待和 1 秒断线等待，全部一致。基于 0.3.315 发布源码的 `nonRootRelease` 重新构建并核验四种 ABI 的对应符号。平板实播仍需正式签名的候选包。[Rust 轮询决策](../../engines/rust/integration/wire/android_control_poll.rs)

Android 和 Windows 使用同一组 Rust HDR 元数据解析逻辑。旧版和扩展消息的 120 组差分通过。Android 的音频线程启动、启动失败清理与停止顺序也由 Rust 编排，64 组原 C 生命周期回放一致。以 0.3.315 正式源码为基线的 `nonRootRelease` 原生构建通过四种 ABI，140 项 Java 测试通过。正式签名和平板实播仍待验收。[音频生命周期](../../engines/rust/integration/wire/android_audio_lifecycle.rs)

Android 视频的启动、失败回滚和停止也已接到 Rust。接收、解码和探活线程的创建与释放顺序由 Rust 决定，Android 保留线程、套接字和渲染器回调的原生调用。63 项 Rust 测试通过，并在以正式 0.3.315 为基线的 `nonRootRelease` 原生构建中确认四种 ABI 均链接到新入口。[视频生命周期](../../engines/rust/integration/wire/android_video_lifecycle.rs)

RustAnything 对照了三种渲染器提交模式下的 42 组启动和停止回放，覆盖两代协议及初始化、套接字和线程故障。调用顺序和返回值一致。关闭 RTP 套接字后，适配层同时清除句柄，避免保留已关闭的值。
