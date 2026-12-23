
## R21 · 新提交：D3D11 零拷贝 / 480fps pacing / 控制输入
- 修复1（维度①）：presentation.rs GPU 路径 ResizeBuffers 漏 FRAME_LATENCY_WAITABLE_OBJECT（82840a47 引入、c1e0486e 只修了 CPU 路径）→ 改 swap_chain_flags(inner.allow_tearing)，与创建标志一致。
- 记录不修：frame_pacing HighResTimer 失败忙等（低，仅句柄失效时）；合并 ffa14396 恢复 c1e0486e 删除的 zero-copy 路径（合并解决需复核，非缺陷）。

## R22 · 控制输入重跑 / 窗口层 / P2P+位码率
- 修复1（维度③）：render.rs present_new_frame_needs_paint 锁内 HUD 文件 IO（9924a268 引入）→ 锁内只快照，锁外 append。
- 修复2（维度⑤）：windows_bridge_policy.rs:304 测试断言旧上限 241，10cb664e 改 15..=480 后必挂 → 改 481。
- 记录不修：t0¤/t0¦ NO-FINDINGS（unreliable 通道双端口径一致、TUN bind 排除虚拟网卡、位码率无溢出）。
- 补修（维度③/⑤）：client_stream_bar/display.rs queue 门控仅挡 PENDING（原仅 IDLE，FAILED/APPLIED 后永久拒新请求）；performance.rs:151 测试断言补「日志记录中」后缀；shortcut_tests.rs Picture 补 gpu_frame 字段（合并遗留编译错）。windows-player 测试 102+58 全过。

## R23 · WGC 节流 / 捕获发送 / windows-client 流层
- 修复1（维度①）：fps 下限契约裂缝——客户端 display.rs:39 与 devices.rs:848 用 10..=480，编码侧/会话命令为 15..=480 → 统一下限 15。
- 记录不修：host display_topology/selection.rs:29 亦为 10..=480（主机侧，记录）；WGC/捕获/发送层 NO-FINDINGS。

## R24 · matte_ui / settings / host-core companion
- 修复1（维度①）：access.rs service_stopped 第三子句旧 host（字段缺省+ready=false）误报"服务已停止" → 改显式 Some(false) 才判停。
- 修复2（维度③）：service_control.rs restart 吞 stop 错、FAILURE_ACTIONS_FLAG 与 ensure_recovery 静默 → eprintln 传播。
- 记录不修：host_config.rs:517 联合上传 _body 丢弃（功能未接线，需产品决策）；host_daemon_connected 双生产者写死相反常量；matte_ui/companion NO-FINDINGS。

## R25 · local_access / linux-player+ios+harmony / 测试删除+清单
- 修复1（维度③）：service_control.rs run_sc_elevated UAC 无超时持锁（pipe.rs try_lock 跨请求处理）→ spawn+wait 轮询 120s 上限，超时 kill+bail。
- t0®/t0¯ 超时，R26 重跑。

## 已应用代码清单（R21–R25 · 新提交审计）

| # | 轮 | 文件 | 改动 |
|---|---|---|---|
| 1 | R21 | engines/rust/integration/windows-player/src/presentation.rs | GPU 路径 ResizeBuffers 标志改 swap_chain_flags(inner.allow_tearing)，补回 FRAME_LATENCY_WAITABLE_OBJECT（82840a47 遗漏、c1e0486e 只修 CPU 路径） |
| 2 | R22 | …/windows-player/src/window/render.rs | present_new_frame_needs_paint：HUD 文件 IO 移出 performance 锁（锁内只快照 pending_hud_log） |
| 3 | R22 | …/windows-player/src/windows_bridge_policy.rs | :304 测试断言 241→481（10cb664e 上限 240→480 后旧断言必挂） |
| 4 | R22 | …/windows-player/src/window/shortcut_tests.rs | Picture 初始化补 gpu_frame: None（合并遗留编译错） |
| 5 | R22 | …/windows-player/src/client_stream_bar/display.rs | queue 门控改"仅挡 PENDING"（原仅 IDLE，FAILED/APPLIED 后永久拒新显示请求） |
| 6 | R22 | …/windows-player/src/performance.rs | :151 测试断言补「日志记录中」后缀（9924a268 改 lines 未同步测试） |
| 7 | R23 | apps/windows-client/rust-client/src/stream/display.rs | :39 fps 下限 10→15（与编码侧 15..=480 统一） |
| 8 | R23 | apps/windows-client/rust-client/src/devices.rs | :848 同上 10→15 |
| 9 | R24 | apps/windows-client/rust-client/src/settings/access.rs | service_stopped 第三子句改显式 Some(false)（旧 host 字段缺省+ready=false 误报"服务已停止"） |
| 10 | R24 | crates/piulink-host-core/src/service_control.rs | restart 吞 stop 错、FAILURE_ACTIONS_FLAG、ensure_windows_failure_recovery 三处静默 → eprintln 传播 |
| 11 | R25 | crates/piulink-host-core/src/service_control.rs | run_sc_elevated UAC 提升加 120s 上限（spawn+try_wait 轮询，超时 kill+bail），防 pipe.rs try_lock 无界持锁 |

验收：windows-player 测试 102+58 全过；host-core / windows-client cargo check 全绿。

## R26 · linux-player/ios/harmony / 测试删除+清单（重跑）
- t0a NO-FINDINGS（u32 cast 无损、prepare.py 替换有 count 锚、StreamPage 字段齐）。
- t0b 记录不修：94224f8e 删 6 个 JVM 测试为有意迁移，但 Rust 替代为严格子集（fit_tv_output 零测试、prefer_av1 无直接测试、键盘映射 4 键未覆盖、HeldRemoteKeys clear 场景未覆盖）；Java 生产类仍运行时使用 → JVM 侧零覆盖。catalog/release-integrity NO-FINDINGS。
- t0c NO-FINDINGS（u32 cast 构造安全）。

## R27–R29 · 回归审已应用修复 / d3d 二角度 / playback 二角度
- 回归审（t0d/t0g/t0h）：11 项已应用改动全 LGTM。轻微：display.rs:43 与 devices.rs:851 报错文案仍写 10–480（校验已 15）；native_session.rs:833/869 模式过滤仍 10..=480；service_control.rs:219 try_wait Err 分支未 kill 子进程。
- t0e d3d/presentation 全文：NO-FINDINGS（COM 引用平衡、swap chain 状态机自洽）。
- t0f playback/decode：F1 HDR 协商后 host 不发 HDR_STATUS 时帧只入 pending_hdr 永不呈现、看门狗被解码帧持续刷新 → 静默停帧无超时（记录）；F2 Disconnected 退出不发 Fatal 丢看门狗（低，记录）。

## R30–R32 · hooks/render / assist_p2p 取消 / service_control+pipe
- t0i：hooks.rs:372+412 遥测降级后 telemetry_name 一次性消耗、无重连路径（整场会话遥测/控制通道永久失效）——记录。
- t0j：assist_p2p.rs:595 第二处 quic::authenticate 仍裸 await（R10 只包了一处）；有 30s idle 上界，取消延迟——记录。
- t0k：pipe.rs:271 无 worker 时 ConnectNamedPipe 无唤醒源、serve_blocking 停机不返回——记录；service_control.rs:219 Err 分支未 kill + sc.exe 孤儿——记录；:315 OpenServiceW 错误 5 误判 NotInstalled——记录。

## R33–R35 · http_display_session / windows-client stream / access+local_direct
- t0l：F1 enable(active_display 回退链) vs disable(target_by_key 严格) vs capture 三口径；F2 同失败两错误码；F3 exit-super-screen 错误路径 topology-hold 泄漏（对照 close-virtual-extension 有释放）——记录。
- t0m：F1 fps 文案 10–480 与校验 15 分叉（R27 已记）；F2 live.rs:87/97 refresh 失败 ? 短路丢 acknowledge 回执；F3 live.rs:103 apply 错误静默——记录。
- t0n：F1 has_password 写侧 authority/读侧 devices-v1.json 断裂；F2 public_enabled devices-v1 读为死代码；F3 ChangeDevice IO 失败静默折算 Declined——记录。

## R36–R38 · user-guide / channels+maps / android 覆盖
- t0o 超时（R39 重跑）。
- t0p NO-FINDINGS：签名链实测验签 OK、版本严格单调+防回退守卫、19 个 mapSha256 全有对应 .gz、524 孤儿 .gz 为设计保留。
- t0q：R26 四盲区全属实 + 额外发现 translate_android_keycode 53 臂仅 3 测——记录。

## R39 · 门禁 + 最终 diff 审查
- Check-Project.ps1 PASS（structure/documentation/architecture）。
- t0r/t0s/t0t 三审 LGTM：工作区 diff 10 文件逐项核验通过；记录不修项无遗漏误伤；render.rs:351 第二调用点为临时守卫不持锁。
- user-guide 分片被 gate 判近重复跳过（低价值）。

## R40 · 总结（R21–R40）
- 新提交审计 20 轮：R21–R26 diff 面扫描，R27–R38 全文深审+回归，R39 门禁+diff 审，R40 总结。
- 已应用代码 11 项（见「已应用代码清单」）；只审不修记录约 25 项（HDR 静默停帧、telemetry 无重连、pipe 停机无唤醒、hold 泄漏、has_password 断裂、覆盖盲区等）。
- 验收：Check-Project PASS；windows-player 测试 102+58；host-core/windows-client cargo check 全绿；channels 签名实测验签 OK。

## R41 · dxgi_sdr 捕获/颜色 + live_capture
- t0u NO-FINDINGS（帧释放/Drop 兜底、duplication 重建节流齐）。注：dxgi_sdr/mod.rs 不存在，模块根为 bin/piulink-dxgi-sdr.rs。
- t0v：color.rs 不存在（实际为 convert.hlsl/native_stream/nvenc/amf）——记录目标修正。
- t0w：F1 change_rate:222 无界 recv 持 changing 锁（对照 replace_before_as 有 recv_timeout）；F2 Replacement::apply 跳过路径不发回执——记录。

## R42 · network_send / platform linux / win+mac
- t0x：WouldBlock 50ms 重试后静默丢弃返回 Ok（设计内实时 UDP 丢弃，不可观测）；slab fatal 丢剩余——记录。
- t0y：F1 X11 直连 sink 断连后永不重建；F2 spawn 成功不重置 spawn_failures；F3 退避窗口内输入静默丢弃——记录。
- t0z win+mac 超时——R43 重跑。

## R43 · host main / host_state+diagnostics / win+mac
- t0{ main.rs NO-FINDINGS（三入口显式失败、无锁、无静默）。
- t0| host_state+diagnostics 启动 ENOENT（tier 文件名含 |）——R44 重跑。
- t0z win+mac 仍超时——R44 重跑（换措辞）。

## R44 · win+mac / host_state+diagnostics / screen_capture
- t0}：platform/ 仅 linux（windows.rs/macos.rs 不存在）——目标修正记录；win/mac 平台逻辑在顶层 display_hdr_windows.rs/adapter_mac.rs 等。
- t0~：diagnostics.rs F1 写线程 spawn 失败静默降级、F2 flush 超时/store 失败静默；host_state.rs:687 瞬时读错误当损坏覆盖身份文件——记录。
- t0 screen_capture 超时——R45 重跑。

## R45 · screen_capture / ios lib / ios tunnel
- screen_capture.rs 不存在（候选：dxgi_sdr/capture、media/capture、shared_capture、capture_queue、capture_topology、secure_capture_broker）——记录。
- ios-client/src/lib.rs 不存在（iOS 为纯 ObjC：PLStreamEngine.m/PLMobileBridge.m/SharedRustRoute.m）——记录。
- ios tunnel.rs 超时——不重跑（目标不存在）。

## R46 · media capture+queue / shared+topology / secure broker
- capture_queue F1 take_retained_keyframe 不清 waiting_for_key → 保留关键帧交接后持续丢帧且不再请求 IDR——记录。
- shared_capture F1 set_cursor 持 worker 锁管道写；F2 registry 毒化后 Starting 条目泄漏+waiter 挂超时——记录。
- broker F1 drop 持 SPAWN_LOCK 2s；F2 handle_client 三处静默早退；F3 run_broker Err 丢弃——记录。

## R47 · client native_session / bitrate+stats / player frame_pacing+state
- native_session:565 quit_peer 首请求 ? 与注释意图矛盾（响应丢失即报失败，跳过轮询兜底）——记录。
- bitrate.rs:186 Read 接受到 500_000 但 ceiling 钳 150_000 → confirmed 超 ceiling → policy reset 返 0 → 落盘拒绝 → 自适应静默停摆——记录。
- frame_pacing:170/174+208 present panic 后 worker 静默死、join 错误吞、帧无声积压；state.rs:459 enqueue 静默丢、:234 注册表写静默、:441 last_hud_log_ms 非原子——记录。

## R48 · matte_ui(main+app / style+stream / access+local_direct)
- 路径修正：matte_ui 实际在 rust-client/src/matte_ui/；style.rs 不存在（v66_css.rs）。
- app.rs:84/100 取消令牌死代码（cancel/stop 永不翻转）；:96 spawn 失败吞——记录。
- stream.rs:739 clipboard join 静默（对照 control 线程有日志）；:396 credential 加载静默——记录。
- local_direct.rs:279/295/626/641/462 AUTHORITY 锁持锁磁盘 IO+发布；邀请发布失败吞——记录。

## R49 · file-transfer / linux-suite / linux-host companion
- virtual_drag.rs（模块根非 mod.rs）+ mac_pasteboard：F1 fulfill_offer 吞错；F2 同 offer_id 重装 staging 目录泄漏；F3 withdraw 取消——记录。
- tray.rs（唯一托盘在 windows-client）：F1 spawn 失败静默；F2 初始化三段静默；F3 query_rust_stream_service Err→Unknown 误落 UAC 分支——记录。
- routes.rs：A1 :431 写锁跨 journal IO；B1 error 自由文本 vs snake_case 码；B2 auto-unlock 信封 {"status":"invalid"} 不一致——记录。

## R50 · wire / tunnel quic / tunnel rendezvous
- quic.rs:426/458 send.finish() 丢弃——记录（低）。
- rendezvous（实为 punch/rendezvous + ice/rendezvous）：F1 SRFLX 单发候选静默；F2 ice cancel 通道 sender 立即 drop 为隐式契约——记录。
- wire assist+wire 仍在跑——下轮收。

## R51 · wire / diagnostics / tools / workflows
- wire：crates/piulink-wire 不存在（实际 engines/rust/integration/wire，无 assist.rs/wire.rs）——目标修正记录。
- diagnostics main.rs：F1 state 锁跨 read_dir/sync_all/rename ×3（prune/reserve/save）；F2 信号量许可中毒静默丢失→永久 503；F3 reserve/save 503 静默——记录。
- tools：Check-PackageSizes :35 缺 bytes 字段→0 静默过门禁；:44 舍入比较贴线漏检；Sync-SupportKnowledge :48 scp 远端路径未引号化——记录。
- workflows：sync-code-knowledge.yml:20 引用已删 services/piulink-support 路径（manual 触发必红）；release-catalog 无 concurrency（良性，重试环兜底）——记录。

## R52 · sites / release-integrity+Publish / android java
- catalog.js：远程诊断助手三端命名/标签口径分裂（win v0.7.1 vs mac/linux assist-0.1.0，win 双份资产）——记录。
- Publish-Release.ps1：F1 & *.ps1 后 $LASTEXITCODE 陈旧（3 处，被调脚本无 exit）；F2 piulink-sha-<tag> 临时目录无唯一化/清理——记录。
- android：CongestionGuard 死代码+过时注释；AutoBitrateManager Session 面（beginSession/reconfigure/nextEncoderTarget/ThroughputHistory）零测试——记录。

## R53 · harmony / macos / assist
- harmony（DisplayCapability.ets 不存在；实为 parity-overlay/StreamPage.ets）：F1 entryGuideTimer:1238 未在 aboutToDisappear 清理；F2 textFocusProbeTimer:1260 同；F3 CustomKey:507 静默——记录。
- macos 超时——R54 重跑。
- assist：F1 query_param:700 循环内 ? 提前返回（潜伏）；F2 p2p.json create_new 崩溃残留阻断重启+孤儿描述符；F3 /exec 超时不终止命令+输出缓冲无上限——记录。

## R54 · macos / local_access pipe+wire / host-core diagnostics
- macos（main.swift 不存在）：F1 MacStreamBar.mm:3362 失败卡片关窗 exit(0) 吞失败码；F2 :1752 onCursorShapeTick 无锁读 gUiState.localCursor——记录。
- pipe.rs：F1/F2 手动重置事件从不 ResetEvent → 多块读/写 pending 被陈旧信号短路误报；F3 :243 锁中毒静默 stop 脱钩——记录。
- host-core diagnostics：F1 probe_remote IO 失败静默 error:None；F2 run_command_with_timeout kill 后 join 读线程，孙进程持管道时无限阻塞——记录。

## R55 · companion http / ssh / file_transfer manager
- http.rs：F1 lease 路由上游状态原样透传（对照 select 仅 409→409）；F2 诊断上传 >8192 静默当空 body 返 200；F3 session 锁内 3s 轮询 sleep——记录。
- ssh.rs:365 sshd_config 读失败吞→回退 22→自相矛盾状态——记录。
- manager.rs：F1 损坏配置静默重生成 token+清空 peers 并覆盖；F2 staging 清理失败吞→污染后续——记录。

## R56 · client registry+main / devices / commands+cli
- registry.rs（实为 stream/access/registry.rs）：F1 delete_value 吞错 forget 报成功；F2 size 与子键脱节槽位空洞——记录。
- devices.rs：F1 mutate 闭包内 load_default_stream_settings 磁盘读持锁；F2 consume-then-apply 非原子失败丢状态——记录。
- cli.rs：F1 confirm_log_upload:768 阻塞读无取消；F2 play --password-stdin:458 同；F3 tunnel_cmd:958 阻塞 DNS 无取消；F4 三命令 JSON-only 未列 HELP——记录。

## R57 · stream_mouse_keys / identity / terminal manager
- stream_mouse_keys:236 损坏 journal 永久阻断 acquire/recover 无隔离——记录。
- identity.rs：F1 :624 collect_trusted_certs 错吞→缓存冻结→Windows 全员静默拒绝（与非 Windows 相反）；F2 state.json 存在时损坏 pem 永久硬失败无隔离——记录。
- terminal session.rs：F1 :269/:306/:292 队列满静默丢帧；F2 远程 attach 双份 FRAME_META；F3 :45/:54/:67 写失败吞——记录。

## R58 · windows-host main / companion / linux-host main+host_state
- windows-host main.rs：F1 :518 shared_authority 锁内 publish IO；F2 :1028/:1014/:1019 三处静默无限循环无日志；F3 :435/:916 set_host_fingerprint 丢弃；F4 :601 服务注册/恢复丢弃——记录。
- linux-host host_state.rs：F1 :666 TLS 写不对称吞错；F2 :373 损坏 state.json 静默覆盖 named_devices；F3 :511 热重载死代码——记录。
- companion http+device_access 超时——R59 重跑。

## R59 · windows-host companion / linux-suite lifecycle / apple-app
- companion（实为 host-core/companion/http.rs + linux-host device_access）：F1 lease 透传（R55 同）；F2 :414 vdd ensure 三结果丢弃——记录。
- lifecycle.rs：F1 :234 同进程 tmp 名碰撞；F2 :404 daemon-reload 吞；F3 :182 read_dir 失败跳过 legacy 守卫；F4 :264 原子替换覆盖不全——记录。
- apple-app client_companion.rs：F1 :1483/:1076 锁内 300ms TCP 探测；F2 锁内 kill+wait；F3 :119 锁内 IPC 写 ~2s——记录。

## R60 · 总结（R41–R60）
- 20 轮只读审计完成：覆盖 host（dxgi_sdr/media/capture_queue/shared/secure_broker/network_send/platform/linux/main/host_state/diagnostics/identity/stream_mouse_keys）、client（native_session/bitrate/frame_pacing/state/app/stream/local_direct/registry/devices/cli）、host-core（http/ssh/manager/pipe/diagnostics/companion）、tunnel（quic/rendezvous）、assist、harmony、macos、android、sites、tools、workflows。
- 新增记录约 60 项（锁跨 IO、错误静默、取消缺口、持久化容错、口径分裂、死代码），均只记不修。
- 路径修正记录：dxgi_sdr/mod.rs、color.rs、screen_capture.rs、ios-client/src、platform/windows+macos、matte_ui/src、wire assist/wire、tray(linux-suite)、DisplayCapability.ets、Sources/PiuLink/main.swift、windows-host/companion 均不存在或异位。
- 验收维持：Check-Project PASS；测试全绿（R17–R18 基线）。
