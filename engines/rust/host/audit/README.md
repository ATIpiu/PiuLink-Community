# Windows Sunshine → Rust 功能核对

范围包含 Windows Host、共用串流内核及 PiuLink 对 Sunshine 的修改。系统 SDK、编解码库和原生界面沿用。每条功能需要记录原入口、Rust 调用路径、正常行为、失败与断开时的行为，以及对应测试。通过首帧只覆盖一次会话的媒体路径。

## 本次盘点

对 Community 的 `apps/stream-engine/upstream.json` 固定的 Sunshine `14ffa6fdaa53f7b51512be2b3d24f3939695403c` 应用 18 个项目补丁，并在固定的 Simple-Web-Server 子模块上应用 2 个依赖补丁。该配方标记为 `2026.516.143833-piulink.20`。此前实际安装的套件 0.2.182 中的清单标记为 `piulink.21-device-access`，记录的 Rust 修订为 `f27fe66`。其额外二进制改动与该配方之间尚待逐项核对。

已找回 `.21-device-access` Windows 最终链接产物和构建脚本。其 EXE 与原套件的 SHA-256 均为 `087d47de1038e37c8c730ed459dfe7d076e2058b1d702b80f1ab7343aef82a30`，配套 Rust DLL 为 `228054e8f51aa75b569548787838073c2b4b54168eabfe8b111f43e471d96d32`。最终链接替换了设备访问相关的 `nvhttp.cpp` 和 `confighttp.cpp` 对象，其他对象沿用前序构建。二十四组差分共 1,282 项，1,237 项一致；另有 3 项普通音质声道映射和 42 项鼠标在显示器边缘的落点按验证结果修正。原行为来自该本地构建所留的源码或随套件交付的 DLL。分块布局和发包节奏比较直接调用原套件 DLL。下面的 1,250 个函数仍是公开 .20 源码清单的口径。

| 核对项 | 已盘点 | 当前证据 |
| --- | ---: | --- |
| 固定主仓库文件、依赖引用及补丁新增文件 | 533 | 逐路径见 [source-files.csv](source-files.csv)。子模块引用不展开计入此数。 |
| 共用和 Windows C/C++ 源码、头文件和工具 | 100 个文件 | 解析到 1,250 个函数定义，位置见 [native-functions.csv](native-functions.csv)。宏展开、声明、条件编译分支及依赖内部代码仍需人工核对。 |
| Windows HLSL 着色器 | 34 个文件 | 与上述 100 个文件合计 39,050 个物理行，含空行和注释。着色器行为需单独验证。 |
| 管理 HTTP API | 25 个方法与路径组合 | [management-routes.csv](management-routes.csv) 中 18 个有通过记录，7 个已实现且仍有验收项。[ViGEmBus 安装](vigembus-install/README.md) 已通过隔离 HTTPS 和 MSI 文件核对，真实提权安装待验收。[改密](admin-password/README.md)、[PIN](admin-pin/README.md) 和 [显示状态重置](reset-display-persistence/README.md) 记录了对应的 Windows 隔离测试。 |

核心传输文件 `src/stream.cpp` 的 38 个函数均已逐条定位到当前 Rust 调用路径和测试证据。[逐函数核验](stream-functions.md) 记录了已核验行为、部分覆盖和已确认的差异。原版发包分块、节奏及视频控制的 162 个 RustAnything 录制样例已在当前分支复跑。

其余 1,161 个函数由 Codex CLI 指定 GPT-6 Luna 并行完成一次静态初审。每行均有原版职责和核验结论，已找到的实现、证据和待查分支登记在 [完整 CSV](luna-native-function-audit.csv)。[审查汇总](luna-native-function-audit.md) 记录通过边界和仍无法判定的项目。

配置、输入和 RTSP 的 66 条未决项已做定向复查。47 条获得新的分类，全表待定位项降为 636 条。[定向复查](luna-native-function-audit.md#配置输入和-rtsp-的定向复查) 记录了未接通的编码器设置、显示映射和输入差异。

视频、Windows 捕获和编码器的 82 条未决项已做定向复查。58 条获得新的分类，全表待定位项降为 578 条。[捕获、颜色与编码器复查](luna-native-function-audit.md#windows-捕获颜色与编码器定向复查) 记录了四组差分回放、WGC 光标控制缺口和多显卡选择差异。

## 已知功能差距

本地套件 0.2.185.52 已完成离线解包、版本与配对基线核对，并用包内 Host 和 Windows 客户端原配对实播。候选版的实际安装升级和整机重启后重连仍需验收。[套件 0.2.185.52 记录](windows-suite18552.md)

按会话、媒体、输入、音频、应用和安装验收的当前结果见 [Windows Host 功能分组验收](functional-acceptance.md)。

套件 0.2.185.46 原地升级、Rust 服务拉起新工作进程和原配对平板的局域网 4K HDR 实播见 [Windows 套件验收](windows-suite18546.md)。前一版的原配对 Windows 接收器两次画面测量见 [0.2.185.45 套件验收](windows-suite18545.md)。

0.2.185.51 搭载 NVIDIA 全局设置恢复和 ViGEmBus 安装入口。已原地升级并保留八个配对，安装版 Windows 客户端和 M367FC 平板均原配对实播通过。Rust 服务成功重启工作进程且平板重连通过。30 色块对照中平板 SDR 最大单通道误差为 2，HDR 截图的亮部被压低。实际整机重启仍待验收。[0.2.185.51 证据](windows-suite18551.md)

隔离构建的 0.2.185.48 包含文件浏览、mDNS 和 IPv4 UPnP。离线媒体校验、原配对授权失败及恢复、Windows 接收器的 56 次灰阶采样均已复测。实际安装升级、重启和平板实播仍待验收。[0.2.185.48 候选验证](windows-suite18548.md) · [上一候选的解包实播](windows-suite18547.md)

候选包构建后的分支追加了诊断日志、CSRF 和 IPv6 UPnP。组合开发构建通过 62 项 Host 测试，另过 2 项采集助手测试及双栈 TLS、Windows DNS-SD 两项单独测试。原配对 Windows 客户端在隔离回环会话显示两次灰阶变化，管理接口也按顺序记录协商、首帧和退出。新功能尚需套件升级和实机网络验收。[诊断实播](admin-logs/README.md) · [IPv6 UPnP 验证](upnp/README.md)

0.2.185.49 将上述三项打入同一个 Windows 套件。直接使用解包的 Host 和 Client，以已有 Windows 配对两次显示桌面。八级 SDR 灰阶的 56 组采样均匹配，实际安装升级、重启和平板实播待验收。[0.2.185.49 证据](windows-suite18549.md)

0.2.185.49 构建后，分支又加入跨进程诊断记录、封面写入与独立配置改密。合并后的开发构建通过 67 项 Host 测试及 2 项采集助手测试。隔离 HTTPS 一并通过日志重启保留、封面写入回滚、改密并发与重启、旧配对复用和管理功能回归。已有 Windows 配对再次实播并验证 RTSP、首帧与退出记录跨工作进程保留。已安装服务改密、真实 IGDB 下载和套件升级重启仍需验收。[日志](admin-logs/README.md) · [封面](cover-upload/README.md) · [密码](admin-password/README.md)

2026-11-29 在 Windows 上使用 RustAnything 5.0.2 对原始 C++ 行为进行录制和回放。

| 比较边界 | 回放结果 | 复现入口 |
| --- | ---: | --- |
| NVENC 参考帧作废、重复请求和驱动失败重试 | 原 .21 DLL 录制的 48 条轨迹全部匹配，另测 9 组真实显卡编码和删帧解码 | [reference_loss.py](native-nvenc/reference_loss.py) |
| NVENC 按帧大小、QP 和关键帧标记自动调整码率 | 三种编码各 1,080 帧，三条轨迹的每帧决策和有效码率均与原 .21 DLL 一致 | [adaptive_trace.py](native-nvenc/adaptive_trace.py) |
| D3D11 NVENC 原地调码率与驱动拒绝后的恢复 | 24/24，原 C++ 请求与本机真实 NVENC 驱动对照 | [native-nvenc](native-nvenc/README.md) |
| 会话内视频码率与内容自适应请求、拒绝 | 46/46，与原 .21 修改版控制回调比对 | [bitrate](bitrate/README.md) |
| HDR 桌面到 SDR 的亮度与色度着色器 | 64/64，完整 NV12 帧共 397,440 字节一致 | [desktop-sdr](desktop-sdr/README.md) |
| HDR 与 4:4:4 桌面色度 | 4:4:4 的 8 位 SDR、10 位 SDR 和 10 位 HDR 各 64 项一致。Windows 已配对客户端实播 H.264 和 HEVC，HEVC HDR 支持切屏与采集进程恢复。 | [desktop-sdr](desktop-sdr/README.md) |
| Windows Graphics Capture | 12/12，涵盖主副屏的 SDR、HDR、无效显示器与恢复。 | [wgc](wgc/README.md) |
| DXGI Desktop Duplication | 指针位图和旋转坐标 144/144。物理屏实测覆盖灰阶、指针移动、竖屏切换和采集恢复。 | [dda](dda/README.md) |
| Windows 兼容采集及软件编码 | WGC/GDI 双屏灰阶与失败恢复 8/8。原配对 Windows 客户端通过两种采集方式和两种软件编码的实播及进程恢复，副屏鼠标位置已修正。 | [compat-capture](compat-capture/README.md) |
| H.264 客户端参考帧限制 | 2/2，原 NVENC 配置与真实 Rust Host 输出的序列头一致 | [announce](announce/README.md) |
| 会话内查询和更改编码分辨率、帧率 | 15/15 项请求结果及操作后的有效编码规格一致，另测编码器失败后保留原画面 | [live-capture](live-capture/README.md) |
| Windows 会话内切换物理采集屏 | 12 项原实现响应回放；另测失败后的画面和指针位置 | [live-capture](live-capture/README.md) |
| Windows 多屏绝对鼠标和黑边定位 | 112/154 与原版一致，42 个边界修正已核对 | [absolute-pointer](absolute-pointer/README.md) |
| Windows Xbox 360 / DualShock 4 手柄 | 320 项原版输入报告差分一致，XInput 和 SDL2 验证虚拟设备、反馈和回收。 | [gamepad](gamepad/README.md) |
| 颜色协商、编码标记和转换系数 | 96/96 | [colorspace](colorspace/README.md) |
| 应用进程保留、退出和快速分离 | 96/96 | [app-lifecycle](app-lifecycle/README.md) |
| 连续音频采集、端点失效和剩余采样 | 81/81，与原 .21 DLL 比较 | [audio-capture](audio-capture/README.md) |
| 环绕声 RTSP 声道映射 | 7/10 与原版一致，3 条按接收端解码顺序修正 | [surround](surround/README.md) |
| 关键帧请求和参考帧失效事件 | 26/26 | [video-control](video-control/README.md) |
| 分块和纠错包数量 | 108/108，覆盖 2,448 种帧布局 | [video-fec](video-fec/README.md) |
| 编码能力通告和 RTSP 描述 | 25/25，覆盖 400 组能力组合 | [codec-support](codec-support/README.md) |
| Windows 编码器选择、配置约束和回退 | 672/672。隔离 Host 使用本机驱动校验自动选择、显式软件及 Media Foundation、AMD/Intel 缺失时的回退。 | [encoder-policy](encoder-policy/README.md) |
| Windows 原生触摸与笔 | 141/141。副屏真实窗口验证两指接触、持续刷新、释放、笔压、笔倾斜及侧键。 | [pen-touch](pen-touch/README.md) |
| Windows 键鼠开关与滚轮 | 96/96。加密控制包通过真实窗口验证拒绝、按键与文本、两轴高精度和低精度余量。原配对 Windows 客户端在默认和关闭键鼠的配置均显示桌面。 | [input-policy](input-policy/README.md) |
| 编码输出的帧边界、关键帧标记和有效负载 | 6/6，覆盖 42 个实际编码包 | [encoded-packets](encoded-packets/README.md) |
| Windows 视频分批发送和等待时间 | 28/28，与原 .21 DLL 比对 | [pacing](pacing/README.md) |
| Windows 音视频 UDP 优先级 | 42/42，覆盖 IPv4 映射地址、协商关闭、注册、系统拒绝和清理。真实 LAN 验证 qWAVE 注册与移除，原配对 Windows 实播验证回环失败后的继续发送。 | [traffic-qos](traffic-qos/README.md) |
| Windows ENet 控制通道优先级 | 161/161，覆盖连接确认与无回复退回普通 UDP。实际 ENet 丢弃三次握手回复后恢复，原配对 Windows 实播三次。 | [control-qos](control-qos/README.md) |
| Windows 双栈监听和会话端点 | 46/46，覆盖默认监听、显式地址、IPv4 映射和 IPv6 作用域。真实套接字验证同端口 HTTP、配对 HTTPS、RTSP 和三路 UDP 的源端点。 | [dual-stack](dual-stack/README.md) |
| Windows mDNS 发现 | 156/156，覆盖实例名、端口、TXT 和注销。Windows 实测可解析临时服务，停服后可确认记录移除。 | [mdns](mdns/README.md) |
| Windows IPv4 UPnP | 72/72，覆盖协议端口、租期和回退。实际 SSDP/SOAP 回环网关验证续租和归属清理。 | [upnp](upnp/README.md) |
| Windows IPv6 UPnP | 54/54，另有一项主动收紧的防火墙状态。Windows 回环网关验证续租、拒绝与超时恢复，物理路由器待测。 | [upnp](upnp/README.md) |
| RTSP ANNOUNCE、视频带宽预留和音频质量 | 96/96，覆盖 2、6、8 声道，与原 .21 DLL 和音频码率表比对 | [announce](announce/README.md) |
| 整数和分数刷新率（含 59.94 Hz） | 70/70，与原视频接口和编解码库比对 | [frame-rate](frame-rate/README.md) |

本机开发套件 0.2.185.3（Host 0.2.182，Client 0.2.70）安装后保留 7 条配对，运行 Rust 服务。原配对 M367FC 经局域网两次连上，点卡片到客户端首帧分别为 15.284 和 13.799 秒，两次断开都回到空闲。4K 自然画面切换后约 0.55 秒的采样仍出现大面积不匹配，花屏、拖影和过曝未通过验收。此前套件的重启记录不能替代本版重启测试。

后续开发套件 0.2.185.5（Host 0.2.184，Client 0.2.70）在同机升级成功，保留 7 条配对及 Host 证书，运行 PiuLinkRustStream，原 Sunshine 服务和安装目录内旧引擎均已移除。原平板卡片经 WLAN 两次显示桌面，分别用时 16.992 秒和 17.482 秒。第二次连接的 4K AV1 动态画面在 15.375 秒窗口内获得 932 个呈现时间戳，平均 60.55 fps，帧间隔 P95 为 25.01 ms。8 级 SDR 灰阶的最大亮度码值差为 1。

同版自然壁纸切换仍失败。Windows 源屏截图已显示新壁纸时，平板有时仍显示上一张。一次采样在切换后 3.175 秒才开始，采到的仍是旧图；下一次采到新图。ADB 截屏有读回开销，以上数字不作为精确显示延迟。接收端同次复测出现无法恢复的视频帧与等待关键帧日志。此版本尚缺最新套件的重启后验收，也尚未通过自然画面、过曝与整机功能等价验收。

同一台 M367FC 的原配对卡经局域网连接本机时，0.2.185.5 一次从点击到首帧为 18.527 秒，其中平板记录显示器准备耗时 15.597 秒。通过 Windows Host 的同一个 .NET API 连续交替读取本机的两个显示器，使用 `localhost` 的四次请求耗时 2044–2131 ms，使用 Rust 实际监听的 `127.0.0.1` 时为 5–7 ms。0.2.185.6 将管理端点改为该回环地址，升级保留 7 条配对及 Host 证书。新套件的两次点击到首帧分别为 1.206 和 1.085 秒，其中显示器准备分别为 450 和 296 ms。每次断开后都确认零活动流、零运行应用。本次短测仅验证连接耗时和断开，画质及重启验收待完成。

0.2.185.9 在同机保留 7 条配对并使用独立 Rust 服务。固定帧率的 FFmpeg 输出在九次静态壁纸显示中产生了 641 个编码包，保留 WGC 时间戳的输出为 10 个。修订版按采集时间发送。持续静止时，当前 WGC 子进程缺少直接请求关键帧的接口，Host 使用备用编码器获取新的桌面快照。这项实现仍需在长期静止桌面上评估资源开销。

M367FC 原卡经局域网连接 0.2.185.9 后，六次全屏壁纸对照的首次截图都匹配 Windows 桌面，接收端记录的不可恢复帧、等待 IDR 和网络丢帧通知均为零。同样的操作在 0.2.185.6 记录到 76、232 和 48 条通知。另一次独立连接在平板本地将真实显示的 RGBA 截图缩小后读回，九次首次采样全部匹配，包含桌面静止 21 秒之后的首次切换。采样自 Windows 切图后约 68–79 ms 开始，232–263 ms 读回完成。这个时间区间含 ADB 和截图开销。连续动画通过 Android SurfaceFlinger 采集到 958 个呈现时间戳，16.317 秒内平均 58.65 fps，帧间隔 P95 为 25.01 ms，4 个间隔超过 33.5 ms，0 个超过 50 ms。8 级 SDR 灰阶最大码值差为 1。自然高光、长期游戏及 HDR 仍待验。

Windows 开发套件 0.2.185.10（Host 0.2.189）的 Rust 管理接口声明可实时枚举显示器。安装版 Host 成功读回两台物理显示器，结束了旧版反复返回 404 的刷新。升级保留原来的七个配对和 Host 身份。M367FC 用原卡经局域网连续两次打开桌面，点击至首帧分别为 1.389 秒和 1.020 秒；两次实播期间引擎各报告一个活动串流，两次断开后活动串流和当前应用 ID 都回到零。

0.2.185.11（Host 0.2.190）在关闭自动修复后也刷新可见的“当前会话”。在已安装的 Windows 界面上关闭该开关，M367FC 从原配对卡点击至首帧为 1.103 秒。用 Windows UI Automation 读到同一控件依次显示 `Ready`、`Streaming · 1`、`Ready`，期间没有手动刷新。断开后引擎报告零个串流且当前应用 ID 为零，自动修复已恢复到测试前设置。

0.2.185.12（Host 0.2.191）已在 Windows 本机升级，身份文件及七个现有配对保持一致，安装版管理接口返回七个设备。新加入的 14 项配对列表差分回放全部通过。隔离配置使用真实 Rust EXE 验证了旧配对迁移、禁用设备、引擎重启及损坏记录恢复，详见 [配对列表测试](paired-clients/README.md)。M367FC 原卡在局域网两次连接并断开，首帧分别为 1.192 秒和 1.074 秒，两次均回到零会话。已安装的 Windows 接收端另用原配对身份和同一安装版引擎，在隔离回环端口连续显示四次与发送端一致的黑白切换。

0.2.185.13（Host 0.2.192）首次启动时导入了本机保留的 Windows 应用目录。安装版管理接口读到两个应用和七个配对。原配对平板经局域网两次打开 Desktop，点击至首帧分别为 1.212 秒和 1.031 秒，活动应用 ID 为 881448767，两次断开后均回到空闲。已安装的 Windows 客户端另在隔离回环端口按名称启动自定义桌面，活动 ID 与所选条目相符，接收窗口的四次黑白切换均匹配。新增 20 项差分及真实协议检查见 [Windows 应用目录](app-catalog/README.md)。

Windows 本机升级至开发套件 0.2.185.14（Host 0.2.193）后保留了七条配对及主机身份。原配对 M367FC 在局域网两次启动桌面，点击至实际首帧分别耗时 1.214 秒和 1.074 秒。两次播放期间均有一路活动串流，每次退出后活动串流和运行应用均为零。外部应用测试覆盖准备失败后的逆序回滚，以及原配对 Windows 客户端在中断后恢复同一应用进程。见 [Windows 应用生命周期](app-lifecycle/README.md)。

0.2.185.15（Host 0.2.194）安装后保留了七条配对，Rust 配置与原有 sunshine.conf 内容一致。原配对 Windows 客户端连接配置了全局命令的隔离端口，两次窗口实播共执行一次准备命令，结束保留的应用后执行一次撤销。安装服务上的原配对平板连续两次从局域网打开桌面，点击至实际首帧分别为 1.112 秒和 0.998 秒，两次退出都恢复为零串流、零应用。

0.2.185.16（Host 0.2.195）的 Windows 接收端分别以 5.1、7.1 的普通和高音质完成四次实播。原配对平板通过局域网连接安装服务，两次点击到首帧分别为 1.202 秒和 1.264 秒，每次断开后为零串流、零应用。七条配对均保留。逐声道测试和实播边界见 [环绕声验收](surround/README.md)。

0.2.185.18（Windows Host 0.2.197）在启动时读取现有 `sunshine.conf` 的 `stream_audio`。已安装的 Windows 客户端使用原配对连接隔离端口，同一桌面及立体声测试音在旧版关闭、新版关闭和新版重新开启三种配置下实播。旧版关闭后仍收到测试音。新版关闭后没有收到首个音频包，解码输出无非零采样，桌面黑白切换和 F15 仍然通过。重新开启后，左 719 Hz 和右 1193 Hz 各有 11 个 100 毫秒窗口匹配。RustAnything 的目录与配置组为 59/59，其中新增 22 个音频开关样例。套件升级保留 7 个配对，原配对平板在默认开启音频的配置下实播两次，从点击到桌面首帧分别为 1.091 和 1.054 秒，两次断开均恢复空闲。全局开关与客户端请求在主机扬声器播放是两个独立设置，后者的虚拟输出选择仍需移植。


0.2.185.19（Host 0.2.198）接入客户端“在主机播放声音”、配置的物理和虚拟输出、会话结束和进程中断后的音频恢复。RustAnything 新增 192 项 Windows 输出选择与格式差分，全部一致。原配对 Windows 客户端的 5.1 六个声道与 7.1 八个声道分别收到独立测试音，7.1 传输时终止 Host，重新启动后核对了三个 Windows 默认角色与原虚拟设备格式。一个独立的 5.1 用例确认用户在串流中另选的通信设备在断开后仍被保留。原平板卡片通过局域网两次连接安装服务，点击至首帧为 1.107 秒与 1.027 秒；两次活动期间均读到 Steam 双声道输出，断开后均恢复原音频设置并回到零会话。升级保留 7 个配对。原实现范围、复现方法及物理扬声器验证边界见[音频路由验收](audio-route/README.md)。


0.2.185.20（Host 0.2.199）支持 Windows SCM 停服时结束会话、运行已启动应用的撤销命令和恢复每个音频角色。原版停机分支的 7 个 RustAnything 用例全部一致。原配对平板实播期间通过 SCM 停止安装服务，上一版停服后仍占用虚拟音频设备。新版在服务保持 Stopped 时已恢复三个默认角色、原虚拟音频格式，且没有遗留恢复记录。带有正常撤销命令的实播停服耗时 0.641 秒；故意让撤销命令等待 45 秒后，服务在 20.672 秒完成停机并收回测试进程。[Windows 停服证据和边界](service-stop/README.md)


0.2.185.17（Host 0.2.196）已在 Windows 本机升级，保留七条配对。原配对 Windows 接收端在一次实播中依次解码出原设备、另一台设备和切回原设备的三个测试音。上一版在中间设备漏掉了测试音。M367FC 原配对卡通过局域网连了两次，首帧分别为 1.235 秒和 1.051 秒。第一次实播中切换了两次默认音频输出，原桌面会话保持活动。Windows 三个输出角色均恢复，两次断开均回到空闲。

| 功能 | 对应源码 | Rust 独立 Host 现状 |
| --- | --- | --- |
| 应用目录、进程生命周期和恢复会话 | `process.cpp`、`nvhttp.cpp` | 可从现有配置读取应用、封面及原始 ID。桌面型条目和带外部进程的条目已验证。应用级准备命令失败可回滚，传输中断后可恢复同一应用。支持全局准备命令及按应用跳过，已验证全局和应用级命令的执行、失败与撤销。UWP 和真实 Steam 行为待验证。 |
| HEVC、AV1、HDR、色度格式 | `video.cpp`、`video_colorspace.cpp`、Windows 着色器 | Windows 客户端已实播 AVC、HEVC、AV1 SDR，HEVC、AV1 10 位 HDR，以及 AVC 8 位、HEVC 8 位和 HEVC 10 位 HDR 4:4:4。本机 NVENC 驱动拒绝 AV1 4:4:4，其他显卡和编码后端仍需验证。 |
| 音频布局 | `audio.cpp`、`platform/windows/audio.cpp` | 支持 2、6、8 声道、普通及高音质和自定义映射。已测 RTSP、WASAPI 与 Opus 多流。已验证全局音频开关、默认输出切换及切回，已验证物理与虚拟端点选择策略及逐声道传输，物理环绕扬声器仍待核对。 |
| 输入回传 | `input.cpp`、`platform/windows/input.cpp` | 键盘、鼠标、滚轮和文字输入已验证。绝对鼠标已验证副屏定位、黑边和不同 DPI。Xbox 360 / DS4 回传已接入，Windows 驱动验证覆盖状态、触控板、陀螺仪和反馈。原生触摸及笔通过副屏窗口验证。物理平板输入及物理手柄执行反馈仍需实机验收。 |
| 运行中调整 | `stream.cpp`、`video.cpp`、`live_capture.h` 及 PiuLink 补丁 | Windows 活跃会话可切换物理采集屏，并从新编码器发送关键帧。可在原会话内调整编码分辨率和帧率。原配对 Windows 接收端已验证 NVENC 会话内修改码率、按画面内容调整与故障恢复。 |
| 网络和设备差异 | `network.cpp`、`upnp.cpp`、`src/nvenc`、`platform/windows` | 本机物理屏上通过的 IPv4、单显卡和单会话路径只覆盖原功能的一部分。其他网卡、GPU 和多用户场景仍需逐项核对。 |

生成清单时，在安装了 `tree-sitter==0.25.2`、`tree-sitter-cpp==0.23.4` 和 `tree-sitter-c==0.24.1` 的 Python 环境运行 `python index.py <已应用补丁的源码目录> <新的输出目录>`。CSV 中的函数定义是人工审查的起点。单凭行数差、函数名或路径匹配无法得出剩余移植百分比。
