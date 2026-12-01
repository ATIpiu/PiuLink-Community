# Windows 桌面 HDR 请求策略

Rust Host 从 `dd_configuration_option`、`dd_hdr_option` 和已认证启动或续连中的 `hdrMode` 得到桌面 HDR 请求。存在有效的外部显示准备时跳过新请求。后加入的观看者沿用首个会话的显示路线。

## RustAnything 回放

夹具直接编译锁定版 Sunshine 的配置解析、`parse_hdr_option` 和 Windows 显示依赖的纯目标状态计算，再回放至生产 Rust 策略。夹具以数组模拟显示目标和主屏镜像组。161 项匹配，包括配置缺省、显式关闭、原本的数字请求、不支持 HDR 的目标和已准备好的路线。4 项额外检查确认畸形 `hdrMode` 不会生成新请求。原版参考分别为 Sunshine `14ffa6fdaa53f7b51512be2b3d24f3939695403c` 和 libdisplaydevice `fe7e6a81f65deae91594702e1a185f47229745b9`。

在 `engines/rust/host` 下运行以下命令。路径参数分别指向包含指定提交的 Git 仓库、编译器、RustAnything 5.0.2 和结果目录。

```powershell
python audit/windows-hdr-policy/verify.py --sunshine $SunshineSource --libdisplaydevice $LibdisplaydeviceSource --cxx $MingwCxx --rustc $Rustc --rust-anything $RustAnything --output $OutputDirectory
```

结果目录内的 `summary.json` 记录参与编译的 Rust 模块 SHA-256，`replay.json` 记录每项对照。Windows Host 的现有单元测试还覆盖配置入口和共享会话。桌面 HDR 写入、显示器身份变更和崩溃恢复需要独立验收。

## Win32 适配层

`display_hdr_windows.rs` 用活动 CCD 源、目标适配器 LUID、目标 ID 和监视器接口路径核对显示器身份。Windows 11 24H2 起使用桌面 HDR 专用查询和设置，旧版本走高级色彩包。Win32 结构测试覆盖 Windows SDK 26100 的大小、位掩码、字段偏移和目标地址。设置入口要求调用方已写入恢复记录，并重新核对当前值、目标身份和写后读回。实际写入和恢复仍待会话事务接入与硬件验证。

Windows Sandbox 只读探针使用同一适配层。在虚拟主屏 `\\.\DISPLAY1` 上读到 1 个活动目标，目标 ID 为 256。系统选择 `DedicatedHdr` 接口，两次读回均为支持 HDR、当前关闭。DUMPBIN 确认该探针只链接了显示读取接口。
