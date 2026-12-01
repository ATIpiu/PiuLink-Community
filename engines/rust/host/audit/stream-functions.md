# Windows Sunshine `src/stream.cpp` 逐函数核验

原版行号来自 `native-functions.csv` 的固定 `.20` 源码。分块、发包节奏和控制回调另使用已有的 `.21-device-access` 原版轨迹。候选代码为迁移分支 `6c92a1c`，本次只更新核验记录。

“已核验”表示该行描述的完整接口职责已有对应代码及证据。“部分核验”表示已确定 Rust 路径和具体通过范围，仍缺对应分支证据。“确认差异”表示在当前独立 Host 调用路径上确认了原版分支缺失、策略不同或明确的支持范围收缩。表中记录差异的行也算完成一次逐函数核对。它们仍有工作项。

## 可复现证据

基于原版已录制的 RustAnything 样例，重新编译当前分支的三个候选探针，复制原版录制目录后重放。测试未重新运行旧引擎或改动安装状态。

| 探针 | 本次结果 | 比较边界 |
| --- | --- | --- |
| [video-fec](video-fec/README.md) | 108/108，0 跳过 | 2,448 种布局的分块、数据及修复分片数、协议冗余比例。 |
| [pacing](pacing/README.md) | 28/28，0 跳过 | 每批发送包数、等待时刻和跨块累计偏移。 |
| [video-control](video-control/README.md) | 26/26，0 跳过 | IDR 请求和引用帧作废的回调及有符号帧号。 |

当前 Windows 源码另通过 71 项默认 Host 测试和 2 项采集辅助程序测试，Host 有 14 项按原定义跳过。表中引用了其他已有证据，其中双栈和第一帧证据来自实际 Winsock 或原配对 Windows 客户端，不能延伸到所有网络和客户端。

## 发包和协议表示

下表 `wire/` 指 `engines/rust/integration/wire/`。其余 Rust 路径从 Host 的 `src/` 起算。

| Sunshine 行号和函数 | Rust 调用路径 | 核验 | 证据及剩余边界 |
| --- | --- | --- | --- |
| 91 `video_short_frame_header_t::payload` | `media.rs` 的 `Sender::send`、`wire/video_header.rs` | 已核验 | 8 字节短头之后紧跟编码帧；`headers_match_modern_wire_and_legacy_size_transitions` 验证短头协议字段，原配对实播证明客户端可消费。 |
| 122 `video_packet_raw_t::payload` | `Sender::send`、`wire/video_sender.rs` | 已核验 | 传输头和原始包头共占分片的前 32 字节，候选分片在 32 字节密文前缀和 32 字节包头之后写入净荷；`header_changes_only_wire_fields` 和实播覆盖头与净荷分界。 |
| 146 `control_header_v2::payload` | `media/rate_control.rs` 的 `send`、`wire/media_crypto.rs` | 已核验 | 内层类型和长度共 4 字节，净荷紧随其后。`control_direction_and_nested_payload_length` 核对方向和嵌套长度，加密控制包通过真实 Windows 输入测试。 |
| 223 `control_encrypted_t::payload` | `wire/media_crypto.rs` 的 `control_packet` | 已核验 | 外层类型、长度、序号共 8 字节；其后为 16 字节 GCM 标签及密文。相同测试覆盖标签与密文分界，认证失败和重放由 `only_authenticated_fresh_recovery_requests_reach_the_encoder` 覆盖。 |
| 237 `round_to_pkcs7_padded` | `wire/media_crypto.rs` 的 `pl_opus_crypt`、`audio.rs::transmit` | 部分核验 | Rust 加密按 PKCS#7 填充并检查目标容量，单测覆盖容量与坏填充。原函数是向 16 字节边界取整的静态容量计算，Rust 固定分片容量的全部边界仍需对照。 |
| 251 `encode_audio` | `audio.rs::transmit`、`pl_opus_crypt` | 确认差异 | 原函数可直接拷贝明文或执行 CBC。Rust 独立 Host 的实际发包始终执行 CBC，加密及失败已测试；原版的明文发包分支在此路径缺失。 |
| 633 `fec_t::data` | `Sender::send` 的 `packet[32..]` | 已核验 | Rust 按分片索引取 Reed–Solomon 输入，传输前缀在 FEC 数据范围外；当前发包代码、分片布局及已加密实播一致。 |
| 637 `fec_t::prefix` | `Sender::send`、`video_cipher.rs` | 确认差异 | 原函数按配置可返回无密文前缀。Rust 独立 Host 实际发送的分片固定有密文前缀。密文路径有逐分片 nonce、标签检查及配对实播证据。 |
| 641 `fec_t::size` | `Sender::send` 的分片数组及 `FrameLayout::repair` | 已核验 | 发送序列的分片总数等于源分片和校验分片之和。108 条 RustAnything 记录覆盖该数量约束。 |
| 646 `fec::encode` | `video_fec.rs`、`Sender::send`、`recovery::pl_video_encode` | 部分核验 | 布局、最小冗余和不可表示边界有差分及 Rust 测试。生产路径零填充尾包后实际生成校验。108 条差分未逐字节比较校验内容，也未测当前候选的平板丢包恢复。 |
| 732 `concat_and_insert` | `Sender::send` 中拼接 8 字节帧头及 `chunks` 写包 | 部分核验 | 实际分片留出协议头并保持帧净荷顺序，2,448 种布局及 HEVC 实播提供间接证据。原函数在头和净荷正好跨分片边界时的完整字节序列还缺直接对照。 |
| 770 `replace` | `encoded_frame.rs`、`Sender::send` | 确认差异 | Sunshine 在关键帧发包时按编码器提供的替换对改写首处命中。Rust 路径从编码器读访问单元后直接发包，未找到等价的发送前通用替换分支。已通过 H.264 SPS 和 HEVC 解码测试；仍需核对哪些后端需要该替换。 |
| 1329 `videoBroadcastThread` | `Sender::send`、`network_send.rs`、`VideoCipher` | 确认差异 | 分块、现有码率下的节奏和批发射失败后的逐包发送有证据。Rust 固定读取 `stream_budget::FEC_PERCENT`，而 Sunshine 支持通过配置调整冗余。全帧精确重放和实际网络丢包效果仍待核对。 |
| 1681 `audioBroadcastThread` | `audio.rs::transmit`、`wire/audio_sender.rs`、`recovery::pl_audio_encode` | 部分核验 | RTP 头、序号、时间戳、四源加两修复、双声道和环绕实播已有证据。原版无加密路径与第 251 行共用缺口，实际丢包恢复及包尺寸错误后的行为需补测。 |

## 控制及事件

| Sunshine 行号和函数 | Rust 调用路径 | 核验 | 证据及剩余边界 |
| --- | --- | --- | --- |
| 269 `control_server_t::bind` | `control_transport/shared.rs::ControlHost` | 部分核验 | 共享 ENet 在协商时按实际本地地址绑定，释放最后一路后可重新绑定。Windows IPv4、IPv6 同端口双客户端已验证。 |
| 296 `control_server_t::map` | `input.rs::SessionInput::receive`、`VideoRequest::decode`、`media.rs::stream` | 部分核验 | 原版运行时注册表由 Rust 固定分派取代，IDR 和引用作废的 26 个回调已回放，限于已映射报文。完整注册表含其他控制包，仍需逐项对照。 |
| 300 `control_server_t::send` | `media/rate_control.rs::send` | 部分核验 | 两条现有路径都在 ENet 通道 0 发可靠包。码率 ACK 及连接恢复实测通过；发送失败时各类反馈的恢复没有完整原版对照。 |
| 311 `control_server_t::flush` | `media.rs` 的 `enet.flush()` | 部分核验 | 已确认首次采集及切换采集时的 HDR 通知，以及主动结束调用 flush。完整发送时序及异常退出验证仍需补充。 |
| 427 `encode_control` | `RateControl::send`、`wire/media_crypto.rs::control_packet` | 确认差异 | Rust 共用库能生成现代与旧式 nonce，但独立 Host 的实际控制入口固定走现代的 12 字节 nonce。Sunshine 还可以采用 16 字节旧式 nonce，且可发送明文控制包。 |
| 482 `control_server_t::get_session` | `control_transport/shared.rs::Routes::event` | 部分核验 | 36 组原版连接令牌和已建连 peer 选择匹配，另有双客户端、错令牌、错来源和 PLAY 前连接的真实控制测试。旧客户端 IP 匹配仍缺。 |
| 554 `control_server_t::call` | `SessionInput::receive`、`VideoRequest::decode` | 部分核验 | 加密、坏标签、重放及截断包有单测。26 条差分覆盖 IDR 和引用帧控制；旧式控制与完整事件分派仍有差距。 |
| 573 `control_server_t::iterate` | `control_transport/shared.rs::dispatch`、`media.rs::stream` | 部分核验 | 每个 ENet peer 独立分发、重试及清理。实测一路退出后另一路仍能解密报文。流循环按已配对控制事件及有效视频探测刷新期限。静默和单类探测仍需独立复测。 |
| 793 `send_feedback_msg` | `gamepad.rs::Feedback::payload`、`media.rs::stream` | 部分核验 | 已接入普通震动、灯光和运动上报请求，补齐独立扳机震动和自适应扳机的共用报文。原 Windows ViGEm 回调没有这两类事件。物理客户端执行和发送失败恢复仍待测。 |
| 898 `send_hdr_mode` | `RateControl::hdr`、`Capture::start_with_notice` | 部分核验 | 77 条 RustAnything 对照覆盖 `0x010e`、启用位、13 个字段、SDR 清零和亮度范围。有原配对 HEVC/AV1 HDR 实播。发送失败与输出变化的完整场景仍需补齐。 [HDR 控制验证](hdr-metadata/README.md) |
| 927 `send_piulink_ack` | `RateControl::reply` | 已核验 | 类型 `0x55a1`，8 字节小端操作和值，经受保护的通道发送。码率差分和实播验收见 [动态码率](bitrate/README.md)。 |
| 938 `controlBroadcastThread` | `media.rs::stream`、`video_control.rs`、`media/rate_control.rs` | 确认差异 | 已验证 IDR、引用作废、码率调整、认证和主动终止的主要路径。原版旧式输入解密和多会话超时循环的全分支尚未覆盖。 |
| 1234 `recvThread` | `media_udp.rs` 的共享 UDP 接收和分发 | 部分核验 | 按报文前 16 字节会话令牌分发，绑定已认证的地址及首个有效 UDP 来源端口。实体 Windows 客户端实播和同端口双客户端分发已测，旧式四字节回退仍缺。 |
| 1887 `recv_ping` | `media_udp.rs`、`audio.rs::start`、`media.rs::stream` | 部分核验 | 音视频等待各自的有效令牌、复用发送端口并在最后一个会话释放。使用会话期限，连接地址回退尚待实现。 |

## 会话建立、关闭和恢复

| Sunshine 行号和函数 | Rust 调用路径 | 核验 | 证据及剩余边界 |
| --- | --- | --- | --- |
| 261 `while_starting_do_nothing` | `session.rs::Sessions::launch`、`Transport::run` | 部分核验 | Rust 通过协商和启动完成信号控制进程顺序，RTSP 提前播放拒绝已有测试。启动尚未完成时停服及并发竞争仍需对照。 |
| 1786 `start_broadcast` | `media_udp.rs`、`control_transport/shared.rs`、`Transport::new` | 部分核验 | Rust 音频、视频及 ENet 按实际本地地址及固定端口共享。会话准入和桌面采集共享仍需接入。 |
| 1853 `end_broadcast` | `Sessions::shutdown`、`media.rs` 退出、`audio.rs::Drop` | 部分核验 | 同机客户端断开后可回到空闲，实机停服曾验证恢复音频及清理测试应用。最新候选的安装版重启和卡住线程等异常路径仍需测量。 |
| 1940 `videoThread` | `media.rs::stream` 的 Cookie、qWAVE 与 `Capture::start_with_notice` | 部分核验 | 确认视频探测成功后才绑定输出及启动采集。qWAVE 拒绝时有原配对实播证据。缺少探测或协商超时时的完整 Windows 恢复矩阵待补。 |
| 1962 `audioThread` | `audio.rs::start`、`transmit` | 部分核验 | 校验 Cookie 后开音频并注册 qWAVE，声音切换和断开恢复有实播。未收到探测、采集失败、并发关闭与原版的组合仍未完整对照。 |
| 1987 `session::state` | `Sessions::status`、会话的原子状态 | 部分核验 | 已有从空闲到串流再到空闲的日志和实际状态。原版细分启动、运行、停止状态，应用保留和状态变化组合还需核对。 |
| 1991 `session::stop` | `Sessions::cancel`、`stop_clients`、`shutdown` | 部分核验 | 已配对拥有者取消、状态复位和撤销路径已有 HTTPS 与实播。尚未逐项验证与仍处启动状态的并发顺序。 |
| 2002 `session::join` | `Sessions::shutdown`、`SessionInput::Drop`、服务停止及原生显示恢复 | 确认差异 | 原版有会话级 10 秒挂起看门狗。Rust 的已验证兜底是服务停止时的 20 秒监管，仅覆盖整服务停止。运行期单次会话卡死后的自恢复及显示恢复仍需核对。 |
| 2056 `session::start` | `Sessions::launch`、`Transport::run`、`media.rs::stream` | 部分核验 | 原配对及授权拒绝、RTSP、三路绑定和画面已有证据。原版兼容客户端和首个/后续并发会话的回调差异待测。 |
| 2098 `session::alloc` | `Sessions::launch`、`Transport::new`、`Sender` 与 `audio.rs::transmit` | 部分核验 | 核对了会话密钥、连接信息、探测 Cookie、音视频序号初值和 FEC 缓冲皆随会话创建。原版非加密和旧式初始化分支不具备等价验证。 |

### 共享音视频 UDP 实测

RustAnything 从原版 `recvThread` 提取新版 PING 的分流分支，核对长度、未知令牌、
令牌偏移和不同注册组合，128 组全部匹配。Windows 的 IPv4 和 IPv6 实际 UDP
测试验证了同一服务端口可分发来自同一 IP、不同端口的两路令牌，拒绝错误来源和
端口迁移，关闭一路后另一路仍能收发。最后一路关闭后，同一端口可以重新绑定。

原配对 Windows Client .50 对隔离 Release Host 完成两次 HEVC 串流，分别达到
60.9 和 61.1 FPS，均匹配左右音频标记。停服回归还覆盖了不完整协商、播放中
退出以及应用撤销，音频配置在完成后恢复。两个并发端点是底层真实 UDP 测试。
通过两个已配对客户端同时实播的验收仍需接通控制和会话准入。
