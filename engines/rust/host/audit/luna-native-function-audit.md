# Windows Sunshine 剩余 1,161 个函数的并行初审

本次审查覆盖 [原始函数索引](native-functions.csv) 中当时全部标为 `unreviewed` 的 1,161 个条目。原版为固定的 Sunshine `14ffa6fdaa53f7b51512be2b3d24f3939695403c` 加该版本的 PiuLink 补丁，Rust 分支基线为 `439768e5bb592124f52955814d504ae9f3489fcf`。通过 Codex CLI `0.171.0-alpha.13.2` 指定 `gpt-6-luna`，以 6 个并行进程处理 45 批，另外对 27 个有更直接源码线索的条目补查了 3 批，其中 10 个取得了新的有效分类。

[完整 CSV](luna-native-function-audit.csv) 每行保留原版函数位置、职责、Rust 源码位置、现有测试或回执引用，以及具体缺口。原始条目与输出逐一校验，共 1,161 个唯一编号。对保留的 1,050 个引用，已在审查提交的文件对应行再次核对原句。每批使用原版函数全文、候选实现和测试摘录。引用存在说明可以复查，行为等价仍需看引用覆盖了哪些分支。

| 第一轮静态初审结论 | 数量 | 含义 |
| --- | ---: | --- |
| `verified` | 1 | 对应实现和已有证据覆盖该行所列职责。 |
| `partial` | 181 | 找到 Rust 路径和部分测试，仍缺其他分支或场景的证据。 |
| `implemented_unverified` | 160 | 找到生产实现，缺直接针对该函数行为的证据。 |
| `replaced` | 115 | 找到标准库、Rust 所有权或现有控制层等替代路径，边界记在每行。 |
| `missing` | 21 | 有具体分支缺失的线索。多个原版函数可能对应同一个缺口。 |
| `unresolved` | 683 | 现有源码或测试摘录不足以下结论，仍需查调用链或补测试。 |

683 项未决中，`utility.h` 占 109 项，`thread_safe.h` 占 50 项，`round_robin.h` 占 27 项。还包括捕获、输入、配置和显示等 Windows 路径。函数数量反映核验记录的覆盖范围。通用辅助函数是否需要独立移植，取决于原版调用点是否由当前的 Rust 路径或标准库接管。

复查了被标为通过的记录。`process.cpp:272` 的运行状态与自动分离阈值已有 [96 组差分](app-lifecycle/README.md)。触点尺寸换算原先引用的通过样例验证了笔倾斜和事件序列，触点长短轴的直接对照仍缺，因此归为 `implemented_unverified`。两条 NVENC 内容自适应记录只有对应的逐帧轨迹和局部边界证据，归为 `partial`。

源代码复查还确认了以下实际差异。

- `input.cpp:652`、`:713` 和 `:743` 的配置键位映射、合成修饰键和长按重发，当前 Rust 主机处理路径仍缺相应分支。`platform/windows/input.cpp:601` 的扫描码路径也尚未接入。[Rust 输入分派](../src/input.rs#L246)
- 原版 `rtsp.cpp:737` 对未知命令返回 404，Rust 默认分支返回 455。该差异需要用对应版本的真实客户端或独立协议验证评估兼容影响。[Rust RTSP 分派](../src/session.rs#L551)
- `confighttp.cpp` 的 ViGEmBus 驱动安装入口仍缺。它是 Windows 管理操作。[管理接口清单](management-routes.csv)

本次是并行静态审查，沿用已有测试结果。跨重启安装、原配对平板画面和丢包、超时等实机行为仍以各自的验收记录为准。原先 89 个已有核验记录保留在 [原始函数索引](native-functions.csv)。

## 配置、输入和 RTSP 的定向复查

从 683 个未决条目中选取 `config.cpp`、`input.cpp` 和 `rtsp.cpp` 的全部 66 条。继续使用 Codex CLI 的 `gpt-6-luna`，以最多 6 个并行进程跑了 7 批。每批增加了原版的设置调用点、输入分派或 RTSP 会话调用点，并定位当前 Windows Rust 路径。结合逐处源码复核，47 条获得新的分类，19 条仍需补充证据。CSV 中的 `+targeted` 指本轮复查，`+source-check` 指另外做了独立源码复核。运行代码的基线保持一致。

| 更新后的静态分类 | 数量 |
| --- | ---: |
| `verified` 已有完整对应证据 | 1 |
| `partial` 已有部分证据 | 181 |
| `implemented_unverified` 有实现待直接验证 | 161 |
| `replaced` 已找到替代路径及其适用边界 | 140 |
| `missing` 原版分支缺失 | 38 |
| `out_of_scope` 属于其他平台 | 4 |
| `unresolved` 仍需追踪 | 636 |

- 原版读取的 `nvenc_twopass`、`nvenc_split_encode`、AMD AMF 的质量、码控和使用场景、Intel QSV 的预设和熵编码选项，都没有通过当前 Rust 配置读取接到编码器。Rust 的驱动与 FFmpeg 路径仍能使用自己选定的参数。原版的可选 SVT-AV1 软件预设也没有接入当前 Windows 软件编码路径。[Rust 配置读取](../src/engine_config.rs#L199) · [编码器参数](../src/codec.rs#L71)
- `dd_mode_remapping` 的往返测试覆盖保存和读回字符串。当前运行路径缺原版三组显示模式映射的解析和应用。输入侧也确认，按键状态只按键码跟踪，原版同时保存标志，原版用于切屏和控制光标的键盘组合未接入 Rust 键盘分派。[配置往返测试](../src/engine_config.rs#L130) · [键盘分派](../src/input.rs#L246)
- 15 个原版输入报文打印函数记录的是诊断格式。当前 Rust 直接分派各类输入包，并以固定事件输出诊断；实际键鼠、触笔或手柄动作的兼容性应看对应分派函数的证据。4 条 VideoToolbox 配置经核对属于 `__APPLE__` 后端，排除出 Windows 移植范围。[Rust 诊断事件](../src/diagnostics.rs#L19)
- RTSP 原版的共享调度和待启动会话槽对应当前的固定端口绑定、单会话工作线程及授权会话状态。对旧版并发顺序和待启动会话清除条件仍保留核对项。[Rust RTSP 会话建立](../src/session.rs#L160) · [协商循环](../src/session.rs#L437)

重跑了 4 项配置和输入测试，覆盖配置字符串往返、UPnP 显式开启、控制包重排及认证后的视频恢复请求。四项全部通过。测试范围不包含上述编码器选项或显示映射的实机行为。

## Windows 捕获、颜色与编码器定向复查

用 Codex CLI 的 `gpt-6-luna` 分 8 批并行复查 82 条未决项，覆盖 `video.cpp`、`video.h` 和 Windows 捕获实现。58 条获得新的分类，保留 24 条未决。另给已经归类的显示初始化函数补记多显卡选择差异。CSV 中的 `+video-targeted` 和 `+video-adapter-source-check` 对应这两类更新。

| 捕获批次后的状态 | 数量 |
| --- | ---: |
| `verified` 已有完整对应证据 | 2 |
| `partial` 已有部分证据 | 194 |
| `implemented_unverified` 有实现待直接验证 | 180 |
| `replaced` 已找到替代路径及其适用边界 | 164 |
| `missing` 原版分支缺失 | 39 |
| `out_of_scope` 属于其他平台 | 4 |
| `unresolved` 仍需追踪 | 578 |

用当前 Rust 分支重新编译候选程序并回放四组 RustAnything 录制，863 项全通过，无跳过。色彩 96 项覆盖范围、位深、转换参数与信令，能力通告 25 项覆盖 HEVC、AV1、4:4:4 和参考帧失效支持的组合，分数帧率 70 项核对数值换算，编码器选择 672 项使用注入的探测结果核对选择和回退。[色彩](colorspace/README.md) · [能力通告](codec-support/README.md) · [分数帧率](frame-rate/README.md) · [编码器策略](encoder-policy/README.md)

后续实播复验覆盖本机已安装的 0.2.185.46 套件。用户确认日常使用中的花屏和过曝已消失。原配对平板在 Rust Host 上复连通过，4K HDR 灰阶与短时连续画面均有实测记录。其他显卡及故障切换仍保留为逐函数验收项。[平板实播复验](windows-suite18546.md#picture-quality-follow-up)

- WGC 光标控制确认缺失。原版每次采样前按当前光标状态更新 WGC 会话属性，Rust 当前使用 SDK 默认值。原版 WGC 显式释放帧并返回状态，Rust 在帧析构时调用 `Close`，释放错误未回传。[`wgc.rs`](../src/dxgi_sdr/wgc.rs#L69)
- 原版 Windows 显示初始化可按 `adapter_name` 选显卡并遍历输出。当前原生 WGC/DDA 捕获从 DXGI 适配器索引 0 选输出。独立枚举预检和原版 DDA 拒绝访问时提前结束的分支也未沿用。[`native_stream.rs`](../src/dxgi_sdr/native_stream.rs#L172) · [`capture.rs`](../src/dxgi_sdr/capture.rs#L96)
- 当前原生 WGC/DDA→NVENC 在捕获纹理所属的 D3D11 设备创建编码输入表面。原版重开共享纹理和管理 keyed mutex 的函数归为已找到替代路径，跨设备组合及互斥失败行为仍待对照。[`native_stream.rs`](../src/dxgi_sdr/native_stream.rs#L204) · [`nvenc.rs`](../src/dxgi_sdr/nvenc.rs#L210)

## Windows 键位和长按重复

已将键位映射、键码与报文标志的组合状态、修饰键补齐、长按重复接入 Windows Rust Host。9 条原先标为缺失的记录更新，其中 2 条覆盖完整，3 条采用键码与标志二元组作为替代，4 条已有实证但保留解析、扫描码、左右修饰键和调度差异。当前清单的缺失项从 39 降至 30，待追踪项仍为 578。输入报文批处理、原版显示切换快捷键、WGC 光标切换与扫描码优先仍有缺口。[键位映射与 Windows 验证](input-policy/README.md#键位映射与重复)

## 扫描码、报文合并与共用基础代码

补齐了 Win32 扫描码和会话输入报文合并，13 条离开缺失状态。WGC 光标开关、显示切换快捷键、实际非 US 客户端的键盘输入仍待验收。原版相对鼠标和滚轮合并的溢出判断已重现并修正。扫描码和报文合并各自通过了对照回放、Windows 输入窗口和原配对 Windows 串流。[扫描码](input-policy/README.md#windows-扫描码) · [报文合并](input-policy/README.md#输入报文合并)

用 Codex CLI 并行运行 GPT-6 Luna。225 条通用工具、调度和同步源码粗查返回的证据不足。补入当前 Rust 所有权、锁、队列和工作进程调用点后再查其中 89 条，接受 11 条分类。另对 103 条显示、Windows 平台与显卡驱动函数做了定向复查，并独立确认其中 5 条显示模式映射函数缺少运行路径。未获得直接证据的条目保留待追踪。

| 扫描码与报文合并后的状态 | 数量 |
| --- | ---: |
| `verified` 已有完整对应证据 | 10 |
| `partial` 已有部分证据 | 203 |
| `implemented_unverified` 有实现待直接验证 | 181 |
| `replaced` 已找到替代路径及其适用边界 | 179 |
| `missing` 原版分支缺失 | 22 |
| `out_of_scope` 属于其他平台 | 4 |
| `unresolved` 仍需追踪 | 562 |

## WASAPI 格式与平台入口

Rust Host 的 WASAPI 回环启动日志已补齐浮点或 PCM、有效位深、采样率和声道布局。原版 90 组格式说明回放全部匹配，Windows 实际音频端点重开通过，同一候选的原配对 Windows 实播也通过两次灰阶切换。[WASAPI 格式验证](audio-capture/README.md#wasapi-format-diagnostics)

Codex CLI 另以 GPT-6 Luna 并行复查 79 条网络、证书、托盘与平台接口，人工回到生产代码后确认 34 条分类。12 条托盘界面函数按保留 Windows 原生 UI 的范围处理，相关服务操作仍按各自入口验收。两条手柄反馈函数确认缺失，分别是独立扳机震动和自适应扳机。证书有效期校验和未知地址族取值的回退与原版存在明确差异。

| 当前状态 | 数量 |
| --- | ---: |
| `verified` 已有完整对应证据 | 11 |
| `partial` 已有部分证据 | 206 |
| `implemented_unverified` 有实现待直接验证 | 189 |
| `replaced` 已找到替代路径及其适用边界 | 188 |
| `missing` 原版分支缺失 | 23 |
| `out_of_scope` 属于其他平台或保留原生界面 | 16 |
| `unresolved` 仍需追踪 | 528 |

## Windows 逐函数复查、RTSP 和编码选项

用 Codex CLI 启动 6 个 GPT-6 Luna 进程，52 批全部返回，核对了 923 个唯一条目。528 条原先仍待追踪，另外 395 条原先已有实现或部分证据。逐行查回 Windows 生产调用点后，在 CSV 更新 39 条，其中 28 条从待追踪重新归类，9 条因编码参数接入从缺失转为部分验证，2 条因协议修改更新证据。代理给出的候选结论出现了只关联模块、未证明实际调用和遗漏原生界面范围等情况，证据不足的条目保留原状态。此轮标记为 `+luna-code-first`。

对最大批的通用工具继续顺着原版调用者逐个核对。用音频编码器的所有权、NVENC 的资源解除映射、DDA 的指针图形缓冲、音频的有效字节切片、RTSP 及输入的协议字节序，以及捕获工作器的持锁写入，确认 25 个原函数在 Rust 中的替代方式。其中 22 条来自 `utility.h`，3 条来自 `sync.h`。CSV 标记为 `+windows-callsite`。指针比较、双锁赋值和并发调度仍需独立核查。

Rust RTSP 已对未知方法及无效 SETUP 流类型返回 `404 NOT FOUND`，回显原请求序号。加密回环对照覆盖这两个分支，同一会话随后仍能处理有效请求。过早 PLAY 保持 455，认证失败及重放仍被拒绝。

编码设置新增 NVENC 双遍和多引擎分片、AMD AMF、Intel Quick Sync，并通过显式配置提供软件 AV1。RustAnything 的 SVT-AV1 预设对照 15 项全通过。SVT-AV1 4.0.1 使用低延迟 CBR 和有限 GOP，NV12 和 P010 各 95 帧用管道完成编码及解码。Host 自动测试通过 80 项，14 项需专门环境或实机条件的测试保留忽略。编码回放示例完成编译。此次未进行远程桌面实播或更换已安装套件。[编码参数和验证范围](encoder-policy/README.md)

| 1,161 条复查清单的当前状态 | 数量 |
| --- | ---: |
| `verified` 已有完整对应证据 | 12 |
| `partial` 已有部分证据 | 216 |
| `implemented_unverified` 有实现待直接验证 | 193 |
| `replaced` 已找到替代路径及其适用边界 | 230 |
| `missing` 已确认缺失 | 14 |
| `out_of_scope` 属于其他平台或保留原生界面 | 21 |
| `unresolved` 仍需追踪 | 475 |

## Windows 显示模式映射

旧配置在授权后的 Rust Host 启动路径应用，6 条原先缺失的记录转为部分验证。RustAnything 对照 41 组规则全通过，已配对 Windows 客户端实播验证 160→60→160 Hz。两次失败实播分别覆盖非法请求 FPS 和 Windows 拒绝不支持的目标，两次均保持 160 Hz 且客户端正常显示。当前清单共有 8 条已确认缺失、222 条部分验证、193 条有实现待直接验证、475 条仍待追踪。真机覆盖范围见 [显示模式映射](display-remapping/README.md)。

## Windows 切屏快捷键和光标采集

输入快捷键和 WGC 光标设置两条从缺失转为部分验证。RustAnything 通过 42 个快捷键用例和 16 个 WGC SDK 用例。原配对 Windows 客户端用 WGC/NVENC、Desktop Duplication/NVENC 和 WGC/软件编码验证了切屏往返和两次光标开关。WGC、Desktop Duplication 和 GDI 的独立采集均验证了静止光标的实际像素变化。当前清单为 6 条已确认缺失、224 条部分验证、193 条有实现待直接验证、475 条待追踪。安装版、平板和多显卡输出顺序待单独验收。[切屏快捷键](input-policy/README.md#windows-切屏和光标快捷键) · [光标验证](wgc/README.md#cursor-visibility)

## Windows 首帧唤醒、手柄型号和 NVENC 预设

首帧唤醒、手柄型号表和 NVENC 预设名称三条由缺失转为部分验证，预设编号到 GUID 的记录也补上直接证据。RustAnything 对照手柄型号和 NVENC 表 20 项，原配对 Windows HEVC 实播验证 P1 与 P4 确实进入驱动，并在切屏后保留。首帧唤醒有定时分支测试和真实 Windows 光标读回，尚缺实际捕获迟迟不出首帧的复现。当前 3 条已确认缺失、228 条部分验证、192 条有实现待直接验证、475 条待追踪。3 条已确认缺失分别是 ViGEmBus 安装入口、独立扳机震动反馈、自适应扳机反馈。[首帧与预设验证](startup-options/README.md)

## ViGEmBus 安装、手柄反馈和 Windows 调用点补查

ViGEmBus 安装入口和两类扳机反馈报文均补齐，三条由缺失改为部分验证。安装入口经隔离 HTTPS 和 Host MSI 解包验证，仍待安装服务上执行 UAC 取消与真实驱动安装。Windows ViGEm 的 Xbox 360 和 DS4 仍沿用原回调能力，回归测试通过。[驱动安装](vigembus-install/README.md) · [手柄反馈](gamepad/README.md)

核对了四条音频队列和分片调用点，并确认轮转迭代器的 27 条定义没有 Windows 调用路径，按项目的 Windows 范围排除。[调用点证据](windows-callsite-scope.md)

| 1,161 条复查清单的当前状态 | 数量 |
| --- | ---: |
| 已有完整对应证据 | 12 |
| 已有部分证据 | 234 |
| 有实现待直接验证 | 192 |
| 已找到替代路径及其适用边界 | 231 |
| 已确认缺失 | 0 |
| 属于其他平台或保留原生界面 | 48 |
| 仍需追踪 | 444 |

## 编码队列满载与 Windows DNS-SD 同步

编码队列现在在满载或跨过超大包后等待独立关键帧。RustAnything 的 5 项正常、超时和唤醒行为回放一致，8 条原版轨迹保留，另 2 项明确核对 Rust 的满载与关闭行为。本机 WGC/NVENC 实测 HEVC 和 AV1 的满载恢复，两路恢复后均可用独立解码器解码。原配对 Windows 接收端实播时中断编码进程，两路分别在 394 和 354 毫秒后再次显示桌面。[编码队列证据](queue-pressure/README.md)

14 条退出待追踪状态。编码队列的容量和可读检查补上使用点。Windows DNS-SD 的 alarm 有 4 条确认由回调完成信道替代，8 条在 Windows 无调用。[调用点补查](windows-callsite-scope.md)

| 1,161 条复查清单的当前状态 | 数量 |
| --- | ---: |
| 已有完整对应证据 | 12 |
| 已有部分证据 | 235 |
| 有实现待直接验证 | 192 |
| 已找到替代路径及其适用边界 | 236 |
| 已确认缺失 | 0 |
| 属于其他平台或保留原生界面 | 56 |
| 仍需追踪 | 430 |

## Windows NVIDIA 驱动应用档案和旧记录恢复

已安装 Host 的应用档案接入 Rust，迁移了原 `nvenc_latency_over_power`。旧 `--restore-nvprefs-undo` 维护命令也已有 Rust 实现。RustAnything 对照 18 项实际固定版决策全过，真实 NVIDIA 驱动的独立档案完成写入、读回、关闭和清理；实际旧恢复记录只读检查通过。原配对 Windows 客户端在新隔离构建实播通过。49 条退出待追踪，其中 8 条确认属于全局 DXGI 设置写入、记录和自动恢复的缺口。[NVIDIA 驱动验收](nvprefs/README.md)

| 1,161 条复查清单的当前状态 | 数量 |
| --- | ---: |
| 已有完整对应证据 | 12 |
| 已有部分证据 | 248 |
| 有实现待直接验证 | 192 |
| 已找到替代路径及其适用边界 | 264 |
| 已确认缺失 | 8 |
| 属于其他平台或保留原生界面 | 56 |
| 仍需追踪 | 381 |

## Windows NVIDIA 全局设置事务

全局设置的 8 条已确认缺失已实现。已安装 Host 启动按配置写入，持有旧格式的独占恢复文件。服务停止和管理重启显式恢复，异常退出由服务使用同一用户令牌调用恢复程序。驱动写入及恢复均检查保存结果。27 项原版差分通过，继承值的记录方式单独对照。真实驱动的独立档案通过正常恢复、进程退出后的恢复和清理，原配对 Windows 客户端的新隔离构建实播通过。正式套件的基准档案、服务重启和跨账户路径随最终安装实证补齐。[全局事务验证](nvprefs/README.md#全局-openglvulkan-生命周期)

| 1,161 条复查清单的当前状态 | 数量 |
| --- | ---: |
| 已有完整对应证据 | 12 |
| 已有部分证据 | 248 |
| 有实现待直接验证 | 192 |
| 已找到替代路径及其适用边界 | 276 |
| 已确认缺失 | 0 |
| 属于其他平台或保留原生界面 | 56 |
| 仍需追踪 | 377 |
