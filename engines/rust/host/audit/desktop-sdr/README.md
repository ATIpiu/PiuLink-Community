# Windows HDR 桌面的 SDR 采集

Rust Host 在 HDR 输出上使用 Desktop Duplication 获取带光标的 FP16 scRGB 图像。Rust 管理 D3D11 资源，读取该显示器的 Windows SDR 白电平，并将图像转换为 NV12。两个平面经 CPU 回读后送入编码器。默认采集顺序先尝试 WGC，再尝试备用采集。可沿用原配置的 `capture = ddx` 单独验证 Desktop Duplication。

## 复现差分

在 Windows x64 安装可用的 D3D11 驱动、Visual Studio C++ 工具和 CMake。从 Host 包运行 `cargo build --locked --release --example dxgi-sdr-replay`。使用独立的输出目录执行：

```powershell
python audit/desktop-sdr/verify.py --source $patchedSunshine --ffmpeg-include $avHeaders --candidate $rustReplayExe --rust-anything $rustAnythingExe --output $outputDir
```

原端编译修改版 Sunshine 的六个顶点和像素着色器入口及 `video_colorspace.cpp`，与 Rust 端在同一 GPU 上处理相同的 FP16 纹理。64 个用例覆盖色块、细密边缘、旋转、缩放、补边，以及 BT.601 和 BT.709 的全范围和限幅范围。RustAnything 回放 64 项全部通过，另行导出完整 NV12 帧逐字节比较，397,440 字节全部相同。

## HDR 与 10 位编码

给同一验证命令加上 `--hdr`，即可录制原 Sunshine 的 PQ 着色器输出并逐样本比较 R16 读回。用 `$env:PIULINK_AUDIT_NV12 = '1'` 可让 Rust 输出经过实际编码器使用的双平面 D3D11 纹理。SDR 仍逐字节接受或拒绝。HDR 每个样本容差为一个 10 位码值，因为原着色器写入 R16_UNORM 后交给编码器读取高十位，Rust 直接量化到 10 位并清零 P010 的保留位。亮度测试另行用 SMPTE ST 2084 计算 0 至 10000 尼特八级灰的参考码值。

Windows HDR 输出的 WGC 和 Desktop Duplication 使用 FP16 scRGB，转换为 Rec.2020 PQ P010，再由 NVENC 生成 HEVC Main 10 或 AV1 10 位码流。10 位客户端连接 SDR 显示器时保留 10 位并使用协商的 SDR 色彩。ENet 的 HDR 状态和编码器码率回复共享加密序号。

附加 `--ffmpeg $ffmpegExe` 时，验证工具会再用 NVENC 编码 HEVC 和 AV1，解码后读取八级灰对应的 10 位数值。

### 套件 0.2.185.38 的验证

* SDR 的 64 个用例哈希和 397,440 字节像素均与原实现相同。HDR 的 64 个用例经逐样本验证通过。397,440 个 10 位样本中有 31,762 个与原实现相差一码，其余相同。HEVC 和 AV1 的首帧解码均保留八级绝对亮度样本的全部码值。
* Windows 已配对客户端在回环隔离端口实际呈现 HEVC HDR、AV1 HDR 和 HEVC 10 位 SDR。同一 HEVC 会话在两个物理显示器间切换 HDR → SDR → HDR，并在采集子进程结束后恢复。
* 套件保留八个配对和主机身份并启用 Rust 服务。原配对 M367FC 在局域网两次呈现 3840×2160 AV1 10 位 HDR。SurfaceFlinger 报告 BT.2020/PQ。点击到首帧分别为 1.353 和 1.124 秒。平板保留原有 HDR 设置。

### 4:4:4 色度验证

运行 `--chroma444 8` 对照原 AYUV 着色器，运行 `--chroma444 10` 对照原 10 位平面着色器，可再加 `--hdr` 选择 PQ。三个模式各 64 个用例，覆盖全范围、限幅、缩放、旋转、补边和细密颜色边缘。8 位逐字节一致。10 位逐样本对照显卡编码器读取的高十位，全部一致。Rust 清零六个保留位，原着色器某些全范围饱和像素会把 R16 写为 0xffff。

H.264 与 HEVC 的 8 位路径直接向 NVENC 注册 D3D11 AYUV。HEVC 10 位路径使用按 Y、U、V 排列的三张全尺寸平面，通过 CUDA 在同一块显卡复制到 NVENC 输入。Windows 客户端使用现有配对实播 H.264 8 位、HEVC 8 位和 HEVC 10 位 HDR。后者在一次会话内完成 HDR → SDR → HDR 切换和采集进程恢复。测试显卡支持 H.264 / HEVC 4:4:4，驱动拒绝了 AV1 4:4:4，Host 的能力位与该结果一致。

使用 `--ffmpeg $ffmpegExe` 时，验证工具还用显卡编码、解码逐像素交替的两种颜色。H.264/HEVC 8 位、HEVC 10 位 SDR 及 HEVC 10 位 HDR 解码后均保留两路色度变化。4K/60 HEVC HDR 4:4:4 在独立 Desktop Duplication 测试中编码 301 帧，预热后为 59.93 fps。已配对 Windows 客户端在 12 秒动态桌面回环实播中平均渲染 57.5 fps。强制 H.264 4:4:4 时，该客户端采用软件解码，短测低于 30 fps。

## 安装版 0.2.185.22 的结果

* 本机独立 4K AV1 编码测量为 300 帧、60.55 fps。M367FC 原卡在局域网内播放动态桌面时，收到 814 个呈现时间戳，15.54 秒平均 52.31 fps，P95 间隔 25.01 ms。两个测试的计时终点不同。
* 播放期间终止采集子进程，安装版引擎在 125 ms 内创建替代进程，平板在原会话内显示后续色块。回环隔离端口的原配对 Windows 接收器也在恢复后显示了黑白切换和彩色测试图。
* 原配对平板的默认 WGC 和备用采集都能显示桌面。备用采集的彩色色块仍有误差，其中红色 RGB(216,48,48) 实测为 (201,30,51)。源端像素差分与平板最终显示分别验收。

## 安装版 0.2.185.23 的色彩与恢复

NV12 管道只传送像素。此前仅给 FFmpeg 输出设置颜色参数，本机 NVENC 生成的 AV1 序列头写出了正确的矩阵，但原色和传递特性都是“未指定”。Rust Host 现将协商的四项参数同时交给原始输入解复用器。硬件回归测试 `native_av1_sequence_header_carries_negotiated_sdr_colors` 通过实际采集入口编码，在四种 SDR 配置下逐项读取序列头。

* M367FC 原配对卡在局域网连接安装版 Host。30 个色块各采样三次，按平板截图自带 ICC 配置转换为 sRGB 后与桌面比较。备用采集最大通道误差从 28 降到 2，默认 WGC 为 2。备用路径中 232、240、246、250、254、255 六级灰的 RGB 都与源值相同。
* 三次连接从点击到显示桌面分别耗时 1.215、1.112、1.070 秒。动态试验收到 847 个呈现时间戳，15.375 秒平均 55.02 fps，P95 间隔 25.01 ms，没有超过 50 ms 的间隔。三场均未记录不可恢复帧、等待 IDR 或网络丢帧通知。退出后恢复原采集设置，安装版引擎报告零个活动串流和零个当前应用。
* 平板会话中断开采集子进程，替代进程在 125 ms 后出现，同一连接继续显示色卡。安装版 Windows 接收器使用原配对身份连入隔离的回环端口，替代进程出现用时 78 ms，随后显示四次黑白切换和 21 个色块，Windows 收到了 F15，接收端解码出两路测试音。该测试使用隔离授权配置，安装服务上需要现场确认的 Windows 接入流程另行验证。
* 套件升级保留七个配对和原主机身份，安装服务为 Rust，原 Sunshine 服务与引擎 EXE 均已移除。这组测量覆盖 HDR 显示器上的 SDR 传输；实际 HDR 视频、其他显卡和长期游戏仍待验证。
