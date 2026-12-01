# Windows 显示模式映射

Windows Host 读取现有 `dd_mode_remapping`。允许显示设备配置且存在规则时，根据 `dd_resolution_option` 和 `dd_refresh_rate_option` 选择 `mixed`、`resolution_only` 或 `refresh_rate_only`。规则按既有顺序处理，匹配字段为空时接受任意请求值。原客户端的 SOPS 设置决定是否允许含分辨率条件或结果的规则。要求请求 FPS 为整数，目标刷新率按有理数保留。坏规则或 Windows 不支持的模式会记录原因并沿用当前桌面模式。

匹配后，Rust 使用与画面采集相同的 DXGI 输出。在授权会话打开、启动应用之前，通过 Windows CCD 验证并临时应用新的显示模式。原始视频协商参数继续用于 RTSP 和编码。应用后读回各显示路径、桌面尺寸和刷新率。会话退出时，如果路径和模式仍与应用时一致，恢复原拓扑。安装版已有的显示恢复日志仍负责自己的事务和故障恢复，规则不会写入 Windows 的持久显示数据库。[Windows CCD 刷新率与目标模式](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_path_target_info)

## RustAnything 差分

对照程序从锁定版 Sunshine 的 `config.h`、`config.cpp` 和 `display_device.cpp` 提取并编译原函数。Rust 候选直接调用生产解析和匹配代码。41 组全部通过，覆盖三种列表、SOPS、优先顺序、空字段、无匹配、整数溢出、非法输入和小数刷新率。Rust 允许只写实际用到的列表。超出 Windows 有理数表示范围的小数会被拒绝。

```powershell
cargo build --release --locked --example display-remapping-replay
python audit/display-remapping/verify.py --source $pinnedSunshine --cxx $gpp --candidate $candidate --rust-anything $rustAnythingExe --output $outputDir
```

## Windows 实播

隔离的候选 Host 使用既有配对身份，通过本机 Windows 客户端 rev.31 播放 HEVC 720p/60。每次都显示了第一帧和两次后续灰阶变化。SDK 验证确认 4K 显示器支持 160 Hz 与 60 Hz，实播读回如下。

| 规则 | 启动前 | 串流中 | 客户端断开后，候选 Host 仍运行 |
| --- | ---: | ---: | ---: |
| 刷新率映射到 60 Hz | 160 Hz | 60 Hz | 160 Hz |
| 请求 FPS 填写 `60.0` | 160 Hz | 160 Hz | 160 Hz |
| 目标 541 Hz，Windows 验证拒绝 | 160 Hz | 160 Hz | 160 Hz |

使用同一配对的 Windows rev.54 接收端补测其余两种规则。仅分辨率的规则将主屏从 3840×2160、160 Hz 切到 2560×1440、160 Hz。混合规则切到 1920×1080、60 Hz。两次均独立读回物理输出设置，接收窗口显示了三次不同的桌面测量色块。副屏的尺寸、刷新率和位置始终未变。正常断开后主屏恢复 3840×2160、160 Hz，Host 回到空闲。

## Host 工作进程恢复

Rust 在临时改模式前保存原拓扑和预期变更，应用后记录 Windows
读回的实际模式。正常断开后按恢复策略还原拓扑。进程异常退出后，新的
交互桌面工作进程仅在当前模式仍属于该会话时恢复。如果显示器
或用户设置已变化，保留当前配置和原恢复记录，供后续核对。

已经用原配对客户端实测正常断开恢复。另一次从 4K 160 Hz
切到 1080p 60 Hz，接收窗口显示三次画面变化后，强制结束隔离
Host。系统当时仍是 1080p 60 Hz，恢复文件仍存在。启动同一
Rust 二进制后读回原来的 4K 160 Hz，副屏模式和位置匹配，
恢复文件随后清除。临时日志测试涵盖写前、写后和其他输出变化。

## 延迟恢复与原应用重连

Rust 接管最后一路断开时的显示恢复策略。默认延迟为 3 秒。应用
仍在运行时可保留模式到应用退出，显式开启断开即恢复的配置则
会在最后一路断开后启动计时。已授权的 Windows 显示准备继续
由其控制层管理。RustAnything 从固定版本的配置解析、断开处理、
应用退出和原恢复调度提取行为，204 项触发、延迟和配置对照一致。

原配对 Windows 客户端在隔离 Host 上实播三组。配置 2400 毫秒后
断开，约 2922 毫秒读回原物理模式。保留应用时，断开超过设定
的 1000 毫秒后重新连接，同一应用进程和模式继续使用，恢复串流
约 60.2 FPS，应用退出后约 1453 毫秒读回原模式。显式设置断开后
恢复时，应用仍运行，约 1765 毫秒读回原模式，对应配置 1300
毫秒。三组均恢复原拓扑、清理恢复记录并回到空闲。另一次通过
配对授权的显示准备连接，从头至尾保留了 Windows 控制层选定的模式。

混合规则的分数刷新率、API 暂不可用时的重试、热插拔、整机重启
恢复和其他显示驱动仍待验证。
