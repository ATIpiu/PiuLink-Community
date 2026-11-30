# Windows 编码器选择

Host 读取现有 `sunshine.conf` 的 `encoder`、`hevc_mode`、`av1_mode` 和 `capture`。Windows 默认顺序是 NVENC、Quick Sync、AMD VCE、Media Foundation、软件编码。显式指定的编码器通过 H.264 探测后优先使用。自动模式会先寻找符合指定 HEVC 和 AV1 要求的后端，找不到时回到能用的后端，并按其实际能力调整这些格式。

历史配置中的 NVENC 双遍选项会传到原生 SDK 和 FFmpeg 回退。分片编码选项传到原生 NVENC，仅在 HEVC 或 AV1 检出多个编码单元时应用；FFmpeg 回退继续由驱动决定分片。未显式配置这些键时沿用当前 Rust Host 的编码预设。AMD AMF 的质量、用法、码控和 AVC 熵编码，以及 Intel Quick Sync 的预设和 AVC 熵编码已接到实际编码命令；能力探测的 FFmpeg 路径与会话使用同一配置。自动测试核对参数和分支，真实 AMD、Intel、NVENC 参数接受与输出仍待验收。

同一次会话的发现、RTSP DESCRIBE/ANNOUNCE、首帧和采集恢复都使用同一个后端。启动时预探测当前配置。成功结果缓存至 DXGI 检测到适配器拓扑变更，失败结果短时缓存后允许重试。软件 HEVC 沿用 Rust Host 的自动通告行为，并依据实际测试通告 10 位和 4:4:4。FFmpeg 探测禁用隐式格式转换。

## 差分回放

```powershell
python audit/encoder-policy/verify.py --source $patchedSunshine --cxx $gpp --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir
```

验证程序从 `video.cpp` 提取 Windows 后端顺序、原选择分支及 HEVC/AV1 模式计算，给两端输入相同的驱动探测结果。672 个用例全部一致，覆盖显式指定、格式约束、无可用后端与回退。该回放验证选择逻辑。逐驱动初始化、每个后端的全部配置项及实际采集条件需要实机验证。

## Windows 本机验证

- 在独立回环 Host 上验证八种配置。RTX 5090 D 自动选 NVENC。显式软件通告 H.264、HEVC SDR/HDR 和 4:4:4。禁用 HEVC 后通告移除该格式。Media Foundation 探测成功并通告 H.264、HEVC 和 AV1 的 8 位模式。当前编解码库缺少 AMD AMF 与 Intel Quick Sync，显式指定这两个后端时回退至 NVENC。
- WGC 实际采集 Windows 桌面，NVENC HEVC 8 位 4:2:0 和软件 HEVC 的四种位深与色度组合均解码成功。每种组合验证了连续两帧的分辨率和解码帧大小。
- 在 D3D11 上对照原 Sunshine 着色器验证 CPU 回读的 4:4:4 Y、U、V 平面。8 位 SDR、10 位 SDR、10 位 HDR 各 64 个用例，覆盖边缘、旋转、缩放和补边。
- 正式套件升级、原配对客户端实播、其他显卡对应的驱动和编解码库分发仍待验证。
