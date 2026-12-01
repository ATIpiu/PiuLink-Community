# Windows HDR 控制消息

Rust Host 在协议 13 的连接中，于首帧前发送显示模式。SDR 使用禁用位及全零元数据。HDR 使用 Windows 输出的峰值、最低和全屏亮度，配合 Rec.2020 原色及 D65 白点。编码器替换后如果显示状态改变，会先发送新的控制消息。

验证脚本从锁定的 Sunshine Windows 源码编译原始显示元数据转换及控制消息明文填充。DXGI 输出使用确定的测试数据。Rust 路径直接编译生产的 `src/media/hdr.rs`。77 条 RustAnything 记录逐字节匹配，包括低亮度换算、16 位可表示边界、SDR 禁用和缺少 DXGI 输出接口。两项单元测试另覆盖非法亮度的饱和处理及禁用字节清零。实际 HDR 显示器、传输失败和 Windows 的 HDR 自动切换需要独立验收。

```powershell
python verify.py --reference <Sunshine-checkout> --limelight <Limelight.h> --tool <rust-anything.exe> --cxx <g++.exe>
```
