# Windows ViGEmBus 安装

Rust 管理监听的 `POST /api/vigembus/install` 保留旧路由的结果格式。安装成功时返回 `status: true` 和 `exit_code: 0`。非零退出码保留在响应中。包缺失、无法启动或无法读取结果时，返回对应的错误。

安装路由要求 Basic 登录、本地来源规则和 `X-CSRF-Token`。通过 `GET /api/csrf-token` 取得令牌。与旧 Sunshine 的一般管理路由相比，这个会启动提权进程的入口也要求无 Origin 的调用方携带令牌。客户端不能传入路径或启动参数。Host 只启动自身 `scripts` 下与原版打包清单 SHA-256 一致的 EXE。同一个 Host 实例同时只允许一个安装请求执行。

运行时用 Win32 `ShellExecuteExW` 的 `runas` 请求提升权限，执行 `/quiet /norestart`，等待安装进程并读取退出码。Windows 根据当前用户及 UAC 策略决定是否显示确认。包以旧版同一份 Nefarius 1.21.442.0 签名安装程序交付。构建 Rust Host 时把安装程序传给 `Stage-WindowsDevelopmentHost.ps1 -ViGEmBusInstaller`，脚本校验签名及散列，WiX 把文件写入 `engine/scripts`。[Microsoft ShellExecuteExW](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shellexecuteexw) · [Nefarius ViGEmBus 1.21.442](https://github.com/nefarius/ViGEmBus/releases/tag/v1.21.442.0)

## Windows 验证

- RustAnything 5.0.2 使用固定版 C++ 安装处理器和模拟安装进程对照 6/6 通过。覆盖文件缺失、退出码 0、1603、3010、启动失败和等待失败。比较错误类型，操作系统的错误详情不参与比较。
- 独立管理 HTTPS 实例覆盖 GET、无密码、无令牌、无效令牌、外部 Origin、缺包、错误文件长度、同长度错误散列及移除错误文件后的恢复。驱动状态接口同时读到真实 ViGEmBus 1.21.442.0。全过程使用临时配置和端口。
- 单元测试检查成功、非零退出、启动取消、等待失败和并发请求。另用真实厂商 EXE 验证运行时散列检查通过，且文件打开期间禁止写入和删除。
- Windows Host MSI 构建通过。解开 MSI 后，`engine/scripts/vigembus_installer.exe` 文件大小为 6,288,904 字节，散列与厂商源文件一致。
- 同轮 Rust 构建用原配对 Windows 接收端实播 WGC/NVENC HEVC。首帧可见时间为客户端启动后 1.900 秒，两次桌面画面变化均匹配，渲染 60.1 FPS，完成双屏切换往返。

安装版的实际 UAC 取消、确认安装、升级、重启和原配对平板回归仍待验收。

```powershell
python audit/vigembus-install/verify.py --source <pinned-Sunshine> --scratch <output> --vcvars <vcvars64.bat> --json-include <nlohmann-include> --cargo <cargo.exe> --rust-anything <rust-anything.exe>
python audit/paired-clients/profile_test.py --host <staged-host> --openssl <openssl.exe> --port <free-port> --check-vigembus-install --check-csrf --check-readonly-management
$env:PIULINK_TEST_VIGEM_INSTALLER = '<signed-vendor-installer>'
cargo test --locked --release --bin piulink-stream-host vigembus_install -- --include-ignored
```
