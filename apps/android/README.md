# Android 手机、平板和电视

PiuLink Android 通过纯 Rust 核心 `libmoonlight-core.so` 连接自己的电脑，提供局域网发现、手动地址、mTLS 设备授权、键鼠、触控与手柄。使用私有邀请时，客户端先核对 Host 身份，再尝试 P2P 直连打洞。[直连邀请](../../docs/rendezvous.md)

## 手机和平板

- 在桌面或游戏中打开快捷栏、键盘或屏幕控制，按设备和网络情况选用码率策略；串流音频采用 Rust NDK AAudio 无锁 SPSC 环形缓冲回调（低卡顿平滑淡出），视频采用 Rust NDK `AMediaCodec` 独立异步排空低延迟硬解。
- 串流中支持 **3 态性能 HUD（关 / 简单 / 详细）**，详细模式实时展示主机编码耗时、客户端解码耗时、排队耗时、端到端估算延迟、RTT 抖动与丢帧率并自动记录日志（关闭即停，全局上限 4 MiB 滚动覆盖）；上传诊断日志时若主机在线将自动触发双端联合上传。
- 可以和已配对电脑双向互传文件。内置远程终端已全部迁移至纯 Rust（`piulink-terminal-v1` mTLS + `russh` Ed25519 SSH），不再依赖 JSch/OkHttp/BouncyCastle。
- Host 配置了兼容的虚拟录音设备时，可将手机麦克风通过 Rust AAudio 采集并回传用于远端会议和游戏语音；进入小窗、后台或断开时自动停止采音。
- 在「设置 → 触控 → 触控板鼠标速度」或已连接桌面的串流菜单中选择速度。默认 1×，可在 0.5× 至 4× 之间选择，设置会在本机保存。

## 获取与构建

最新正式签名版（包名 `labs.atipiu.piulink`）与校验信息见 [官网下载页](https://blog.atipiu.org/piulink/) 或 GitHub Releases（当前目录配置版本为 `0.3.412`，`arm64-v8a` 体积约 `5.93 MiB`）。手机、平板与电视默认选通用版（`nonRoot-universal`），确认系统支持 `arm64-v8a` 的用户可选 ARM64 专用版（`nonRoot-arm64-v8a`），两版功能相同。

Android 工程已全面完成纯 Rust 化，所有网络/加密/配对/串流/音视频/输入状态机/文件传输/终端/麦克风均由 `engines/rust/`（`release-android` `opt-level="z"` + LTO）构建产出 `libmoonlight-core.so`，并已彻底移除历史遗留 `app/src/main/jni/` C 代码、OkHttp、JSch、BouncyCastle 运行时、JmDNS 与 JCodec。[Android 源码位置](ANDROID_REPOSITORY.md) · [Android 工程](../../piulink-android/README.md) · [开发指南](../../docs/DEVELOPMENT.md)
