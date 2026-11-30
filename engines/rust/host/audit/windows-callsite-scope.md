# Windows 调用点补查

## 轮转迭代器

在应用 PiuLink 补丁的 Sunshine 源码中，`src/round_robin.h` 的唯一外部派生类是 `src/platform/linux/kmsgrab.cpp:247` 的 DRM Plane 迭代器。`src/platform/linux/wayland.cpp:22` 包含该头文件。`cmake/compile_definitions/linux.cmake:101,226` 将两个源文件分别列入 Linux KMS 和 Wayland 构建。`cmake/compile_definitions/common.cmake:117` 的公共文件列表登记了头文件。Windows 没有独立或间接的包含点，也没有实例化这些模板的调用。源码清单中的 27 个定义按 Windows 目标范围排除。

核查从固定源码根目录搜索头文件名、名称空间、两个类型和工厂。固定源码修订和补丁清单见[审计首页](README.md)。

```powershell
git grep -n -E 'round_robin[.]h|make_round_robin|round_robin_util|it_wrap_t' -- ':!src/round_robin.h'
```

## 音频样本队列和分片

原版 `src/audio.cpp` 的采集、编码和包发送通过队列解耦。Rust 的 WASAPI、Opus、分片和 UDP 发送路径由同一个音频工作线程顺序执行。音频分片用固定数组索引替换了旧 `buffer_t` 指针表的索引。队列产消、满载时处理、有限等待和停止唤醒仍按各自调用点验收。已找到读写路径的通用函数更新在 [1,161 条核验表](luna-native-function-audit.csv)。
