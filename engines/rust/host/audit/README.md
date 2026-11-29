# Windows Sunshine → Rust 功能核对

范围包含 Windows Host、共用串流内核及 PiuLink 对 Sunshine 的修改。系统 SDK、编解码库和原生界面沿用。每条功能需要记录原入口、Rust 调用路径、正常行为、失败与断开时的行为，以及对应测试。通过首帧只覆盖一次会话的媒体路径。

## 本次盘点

对 Community 的 `apps/stream-engine/upstream.json` 固定的 Sunshine `14ffa6fdaa53f7b51512be2b3d24f3939695403c` 应用 18 个项目补丁，并在固定的 Simple-Web-Server 子模块上应用 2 个依赖补丁。该配方标记为 `2026.516.143833-piulink.20`。此前实际安装的套件 0.2.182 中的清单标记为 `piulink.21-device-access`，记录的 Rust 修订为 `f27fe66`。其额外二进制改动与该配方之间尚待逐项核对。

已找回 `.21-device-access` Windows 最终链接产物和构建脚本。其 EXE 与原套件的 SHA-256 均为 `087d47de1038e37c8c730ed459dfe7d076e2058b1d702b80f1ab7343aef82a30`，配套 Rust DLL 为 `228054e8f51aa75b569548787838073c2b4b54168eabfe8b111f43e471d96d32`。最终链接替换了设备访问相关的 `nvhttp.cpp` 和 `confighttp.cpp` 对象，其他对象沿用前序构建。七组差分共 349 项，均已对照这份本地构建所留的源码或随套件交付的 DLL 回放通过。分块布局和发包节奏比较直接调用原套件 DLL。下面的 1,250 个函数仍是公开 .20 源码清单的口径。

| 核对项 | 已盘点 | 当前证据 |
| --- | ---: | --- |
| 固定主仓库文件、依赖引用及补丁新增文件 | 533 | 逐路径见 [source-files.csv](source-files.csv)。子模块引用不展开计入此数。 |
| 共用和 Windows C/C++ 源码、头文件和工具 | 100 个文件 | 解析到 1,250 个函数定义，位置见 [native-functions.csv](native-functions.csv)。宏展开、声明、条件编译分支及依赖内部代码仍需人工核对。 |
| Windows HLSL 着色器 | 34 个文件 | 与上述 100 个文件合计 39,050 个物理行，含空行和注释。着色器行为需单独验证。 |
| 管理 HTTP API | 25 个方法与路径组合 | [management-routes.csv](management-routes.csv) 中 6 个在 Rust 有入口，19 个没有对应处理器。已有入口仍需校验请求、响应、持久化和错误语义。 |

## 已知功能差距

2026-11-29 在 Windows 上使用 RustAnything 5.0.2 对原始 C++ 行为进行录制和回放。

| 比较边界 | 回放结果 | 复现入口 |
| --- | ---: | --- |
| 颜色协商、编码标记和转换系数 | 96/96 | [colorspace](colorspace/README.md) |
| 关键帧请求和参考帧失效事件 | 26/26 | [video-control](video-control/README.md) |
| 分块和纠错包数量 | 108/108，覆盖 2,448 种帧布局 | [video-fec](video-fec/README.md) |
| 编码能力通告和 RTSP 描述 | 25/25，覆盖 400 组能力组合 | [codec-support](codec-support/README.md) |
| 编码输出的帧边界、关键帧标记和有效负载 | 6/6，覆盖 42 个实际编码包 | [encoded-packets](encoded-packets/README.md) |
| Windows 视频分批发送和等待时间 | 28/28，与原 .21 DLL 比对 | [pacing](pacing/README.md) |
| RTSP ANNOUNCE、视频带宽预留和立体声音质 | 60/60，与原 .21 DLL 和音频码率表比对 | [announce](announce/README.md) |

本机开发套件 0.2.185.3（Host 0.2.182，Client 0.2.70）安装后保留 7 条配对，运行 Rust 服务。原配对 M367FC 经局域网两次连上，点卡片到客户端首帧分别为 15.284 和 13.799 秒，两次断开都回到空闲。4K 自然画面切换后约 0.55 秒的采样仍出现大面积不匹配，花屏、拖影和过曝未通过验收。此前套件的重启记录不能替代本版重启测试。

后续开发套件 0.2.185.5（Host 0.2.184，Client 0.2.70）在同机升级成功，保留 7 条配对及 Host 证书，运行 PiuLinkRustStream，原 Sunshine 服务和安装目录内旧引擎均已移除。原平板卡片经 WLAN 两次显示桌面，分别用时 16.992 秒和 17.482 秒。第二次连接的 4K AV1 动态画面在 15.375 秒窗口内获得 932 个呈现时间戳，平均 60.55 fps，帧间隔 P95 为 25.01 ms。8 级 SDR 灰阶的最大亮度码值差为 1。

同版自然壁纸切换仍失败。Windows 源屏截图已显示新壁纸时，平板有时仍显示上一张。一次采样在切换后 3.175 秒才开始，采到的仍是旧图；下一次采到新图。ADB 截屏有读回开销，以上数字不作为精确显示延迟。接收端同次复测出现无法恢复的视频帧与等待关键帧日志。此版本尚缺最新套件的重启后验收，也尚未通过自然画面、过曝与整机功能等价验收。

同一台 M367FC 的原配对卡经局域网连接本机时，0.2.185.5 一次从点击到首帧为 18.527 秒，其中平板记录显示器准备耗时 15.597 秒。通过 Windows Host 的同一个 .NET API 连续交替读取本机的两个显示器，使用 `localhost` 的四次请求耗时 2044–2131 ms，使用 Rust 实际监听的 `127.0.0.1` 时为 5–7 ms。0.2.185.6 将管理端点改为该回环地址，升级保留 7 条配对及 Host 证书。新套件的两次点击到首帧分别为 1.206 和 1.085 秒，其中显示器准备分别为 450 和 296 ms。每次断开后都确认零活动流、零运行应用。本次短测仅验证连接耗时和断开，画质及重启验收待完成。

| 功能 | 对应源码 | Rust 独立 Host 现状 |
| --- | --- | --- |
| 应用目录、进程生命周期和恢复会话 | `process.cpp`、`nvhttp.cpp` | 公开入口列出 Desktop，`/resume` 返回 503。现有桌面重新启动和恢复原应用需要分开测试。 |
| HEVC、AV1、HDR、色度格式 | `video.cpp`、`video_colorspace.cpp`、Windows 着色器 | 候选 Host 已通过 Windows 客户端 AVC、HEVC、AV1 SDR 实播。0.2.185.3 使用 AVC。HDR、4:4:4 及不同显示设备仍需验证。 |
| 音频布局 | `audio.cpp`、`platform/windows/audio.cpp` | SDP 只接受双声道。环绕声、声道映射和端点切换待核对。 |
| 输入回传 | `input.cpp`、`platform/windows/input.cpp` | 已有键盘、鼠标、滚轮和文字输入处理。原生触摸、笔、控制器及反馈仍需对应实现和设备验证。 |
| 运行中调整 | `stream.cpp`、`video.cpp`、`live_capture.h` 及 PiuLink 补丁 | 当前单次启动配置不能覆盖原实现的换屏、改分辨率、改帧率、码率调整和重建编码器。 |
| 网络和设备差异 | `network.cpp`、`upnp.cpp`、`src/nvenc`、`platform/windows` | 本机物理屏上通过的 IPv4、单显卡和单会话路径只覆盖原功能的一部分。其他网卡、GPU 和多用户场景仍需逐项核对。 |

生成清单时，在安装了 `tree-sitter==0.25.2`、`tree-sitter-cpp==0.23.4` 和 `tree-sitter-c==0.24.1` 的 Python 环境运行 `python index.py <已应用补丁的源码目录> <新的输出目录>`。CSV 中的函数定义是人工审查的起点。单凭行数差、函数名或路径匹配无法得出剩余移植百分比。
