# Windows 输入封包迁移验证

Windows 串流客户端从 `6.1.0-piulink.21` 起使用共享 Rust 实现生成键盘、相对和绝对鼠标、按键、纵向和横向滚轮及手柄状态封包。相对鼠标的大位移拆包和连续手柄状态的合并判定也使用 Rust。原生输入接口继续管理队列、加密和发送。

在准备好固定版本的 Moonlight Qt 子模块、RustAnything CLI、MinGW 和 Rust 工具链后运行：

```powershell
python apps/windows-client/engine/audit/input-wire/verify.py --source $pinnedQt --cxx $gpp --rustc $rustc --rust-anything $rustAnythingExe --output $outputDir
```

153 条 RustAnything 回放比较固定 Moonlight C 实现和 Windows 构建使用的 Rust 绑定。回放检查封包字节、拆包的继续发送标记、手柄通道和可靠性标记，以及会阻止手柄合并的状态变化。样本覆盖旧版 GFE、Sunshine 兼容协议、左右修饰键、坐标和滚动边界，以及旧版手柄调用中的符号扩展。

Windows x64 开发引擎构建通过。原配对身份在隔离的本机 Rust Host 上连续连接两次，均播放 720p HEVC 桌面，客户端均报告渲染 59.9 FPS。两次 F15 按下和释放均经串流到达 Windows，断开后 Host 恢复空闲。鼠标和手柄本轮完成封包差分回放，实体鼠标和手柄的跨设备输入留待现场验证。

## Windows 输入发送线程

`6.1.0-piulink.58` 与 Android 共用 Rust 输入发送循环。Rust 决定输入
发送顺序、1 毫秒合批、鼠标位移拆分、触笔和手柄合并、陀螺仪可靠性
标记和 UTF-8 码点边界。Windows 适配层保留队列、互斥锁及加密传输。

固定版 Moonlight C 与上一版 Windows 生成的 C 调用路径分别和新路径
对照。两套 RustAnything 都匹配相同的 120 个用例，覆盖输出字节、
顺序、可靠性和释放。两个额外用例验证截断或分隔错误的 UTF-8 不会
阻断随后的按键。常规 Windows Release 构建核对了共享 Rust 入口。

原配对 Windows 客户端用这版引擎在隔离 Rust Host 实播 720p60
HEVC 桌面，接收端报告渲染 60.1 FPS。F15 按下和释放都经过新
发送线程到达 Windows，断开后 Host 回到空闲。
