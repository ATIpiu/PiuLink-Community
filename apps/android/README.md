# Android 手机、平板和电视

PiuLink Android 通过纯 Rust 核心 `libmoonlight-core.so` 连接自己的电脑，提供局域网发现、手动地址、mTLS 设备授权、键鼠、触控与手柄。使用私有邀请时，客户端先核对 Host 身份，再尝试 P2P 直连打洞。[直连邀请](../../docs/rendezvous.md)

## 手机和平板

- 在桌面或游戏中打开快捷栏、键盘或屏幕控制，按设备和网络情况选用码率策略。
- 可以和已配对电脑互传文件。内置 SSH 终端单独验证主机指纹，在支持 tmux 的环境中可重新接入保留的会话。
- Host 配置了兼容的虚拟录音设备时，可将手机麦克风用于远端会议和游戏语音。客户端在授权后采集，进入小窗、后台或断开时停止采音。
- 在「设置 → 触控 → 触控板鼠标速度」或已连接桌面的串流菜单中选择速度。默认 1×，可在 0.5× 至 4× 之间选择，设置会在本机保存。

## 获取与构建

最新正式签名版（包名 `labs.atipiu.piulink`）与校验信息见 [官网下载页](https://blog.atipiu.org/piulink/) 或 GitHub Releases（当前目录配置版本为 `0.3.411`）。手机、平板与电视默认选通用版（`nonRoot-universal`），确认系统支持 `arm64-v8a` 的用户可选 ARM64 专用版（`nonRoot-arm64-v8a`），两版功能相同。

Android 工程已直接包含纯 Rust 跨平台串流与直连内核，通过 Cargo 与 Android NDK LLVM 编译 `libmoonlight-core.so`，不再依赖 `moonlight-common-c`、C `enet`、预编译 `openssl` 或子模块。[Android 源码位置](ANDROID_REPOSITORY.md) · [Android 工程](../../piulink-android/README.md) · [开发指南](../../docs/DEVELOPMENT.md)
