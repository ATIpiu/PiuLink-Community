# Windows 编码器选择

Host 读取现有 `sunshine.conf` 的 `encoder`、`hevc_mode`、`av1_mode` 和 `capture`。Windows 默认顺序是 NVENC、Quick Sync、AMD VCE、Media Foundation、软件编码。显式指定的编码器通过 H.264 探测后优先使用。自动模式会先寻找符合指定 HEVC 和 AV1 要求的后端，找不到时回到能用的后端，并按其实际能力调整这些格式。

历史配置中的 NVENC 双遍选项会传到原生 SDK 和 FFmpeg 回退。分片编码选项传到原生 NVENC，仅在 HEVC 或 AV1 检出多个编码单元时应用；FFmpeg 回退继续由驱动决定分片。未显式配置这些键时沿用当前 Rust Host 的编码预设。AMD AMF 的质量、用法、码控和 AVC 熵编码，以及 Intel Quick Sync 的预设和 AVC 熵编码已接到实际编码命令；能力探测的 FFmpeg 路径与会话使用同一配置。自动测试核对参数和分支，真实 AMD、Intel、NVENC 参数接受与输出仍待验收。

## 可选软件 AV1

同时配置 `encoder=software` 和 `av1_mode=2` 或 `3` 后，Host 探测编解码包中的 SVT-AV1。自动选择仍保持原有行为。跟随 `sw_preset` 的原版转换表，采用低延迟 CBR 与有限长度的 GOP。当前 SVT-AV1 4.0.1 会拒绝旧版可选分支使用的低延迟 VBR 与无限 GOP 组合。

RustAnything 对照锁定版 Sunshine 的预设函数，15 项全部匹配，覆盖九个预设、未设置及无效输入。按 Host 的管道与封包元数据参数回放 NV12 和 P010，分别在保持输入打开时获得首个码流包。两个 320×240/30 回放各编码并解码 95 帧，关键帧均在索引 0、30、60、90。SVT-AV1 4.0.1 会把低延迟模式下小于 7 的预设提升到 7。真实桌面帧率、丢包后的关键帧恢复和 HDR 画质仍待验收。

同一次会话的发现、RTSP DESCRIBE/ANNOUNCE、首帧和采集恢复都使用同一个后端。启动时预探测当前配置。成功结果缓存至 DXGI 检测到适配器拓扑变更，失败结果短时缓存后允许重试。软件 HEVC 沿用 Rust Host 的自动通告行为，并依据实际测试通告 10 位和 4:4:4。FFmpeg 探测禁用隐式格式转换。

## 差分回放

```powershell
python audit/encoder-policy/verify.py --source $patchedSunshine --cxx $gpp --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir
```

验证程序从 `video.cpp` 提取 Windows 后端顺序、原选择分支及 HEVC/AV1 模式计算，给两端输入相同的驱动探测结果。672 个用例全部一致，覆盖显式指定、格式约束、无可用后端与回退。该回放验证选择逻辑。逐驱动初始化、每个后端的全部配置项及实际采集条件需要实机验证。

## AMD AMF 与 Intel Quick Sync 的能力限制

Windows Host 在实际编码探测前应用原 Sunshine 的编码器限制。Quick Sync 的 H.264 和 AV1 不通告 4:4:4，HEVC 保留驱动探测。AMD AMF 低于 1.4.30.0 时跳过 AV1，低于 1.4.23.0 时跳过 10 位 HDR。Host 只从 Windows 系统目录加载 AMF 驱动库。遇到库缺失、导出缺失或版本查询失败时，由实际编码探测决定。

当前 FFmpeg 路径可把 CPU 回读的画面送到另一块显卡上的编码器。此检查针对编码后端，不限制采集显卡厂商。原版 QSV 和 AMF 的 D3D11 硬件帧及 Intel 派生硬件上下文仍待迁移。真实 AMD、Intel 串流仍待验证。

```powershell
python audit/encoder-policy/verify-hardware-profiles.py --source $patchedSunshine --cxx $gpp --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir
```

RustAnything 5.0.2 将固定版 Sunshine 的 Windows `display_vram_t::is_codec_supported` 与生产 Rust 能力判断对照，192/192 项一致。用例提供合成的适配器和驱动返回值，覆盖三种编码、位深和色度组合、两个版本边界及三种查询失败。

## Windows 本机验证

- 在独立回环 Host 上验证八种配置。RTX 5090 D 自动选 NVENC。显式软件通告 H.264、HEVC SDR/HDR 和 4:4:4。禁用 HEVC 后通告移除该格式。Media Foundation 探测成功并通告 H.264、HEVC 和 AV1 的 8 位模式。当前编解码库缺少 AMD AMF 与 Intel Quick Sync，显式指定这两个后端时回退至 NVENC。
- WGC 实际采集 Windows 桌面，NVENC HEVC 8 位 4:2:0 和软件 HEVC 的四种位深与色度组合均解码成功。每种组合验证了连续两帧的分辨率和解码帧大小。
- 在 D3D11 上对照原 Sunshine 着色器验证 CPU 回读的 4:4:4 Y、U、V 平面。8 位 SDR、10 位 SDR、10 位 HDR 各 64 个用例，覆盖边缘、旋转、缩放和补边。
- 正式套件升级、原配对客户端实播、其他显卡对应的驱动和编解码库分发仍待验证。
