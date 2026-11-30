# Windows Host 配置语言和 ViGEmBus 状态

`GET /api/configLocale` 返回 `{"locale":"en","status":true}` 一类的配置语言信息。Host 启动时读取 `sunshine.conf`，保留原版的 22 个语言值、大小写比较和缺省 `en` 行为。`GET /api/vigembus/status` 使用 Windows 文件版本 API 读取 `System32/drivers/ViGEmBus.sys` 的固定版本资源。成功时返回四段版本号，兼容阈值为 1.17。文件缺失或版本资源不可读时返回 `installed: false`、空版本号及 `version_compatible: false`。

两个处理器沿用 Rust Native Host 的回环 TLS 管理监听和 Basic 认证。Sunshine Web UI 的 `configLocale` 原路由允许未认证读取，Rust Native Host 在未认证时返回 401。驱动的 `packaged_version` 字段保留原版的 `1.21.442.0`，表示原版安装器的版本。驱动查询只读取系统文件的版本元数据。

## 对照方法

对照夹具直接编译固定 Sunshine 源码中的配置解析、路由处理器和 Windows 文件版本读取。RustAnything 5.0.2 录制成功响应，并对实际 Rust 模块回放，40 项全部匹配。案例涵盖全部配置语言、缺省、非法值、空值、重复项、空白与注释，以及驱动的兼容边界、缺失、不可读版本和本机实际文件。驱动边界用临时路径下带 Windows 版本资源的测试文件。

```powershell
python engines/rust/host/audit/admin-readonly/verify.py --source <Sunshine源码> --json-include <nlohmann单头文件目录> --cxx <g++.exe> --windres <windres.exe> --cargo <cargo.exe> --rust-anything <rust-anything.exe> --output <隔离输出目录>
```

真实 HTTP 验收使用独立证书、账号、配置、端口及数据目录。通过两条路由的认证成功、空凭据和无效凭据测试，验证配对客户端所用的串流 HTTPS 端口不提供该管理路由。分别启动默认语言、`zh_TW` 和无效语言配置，本机驱动状态与文件版本资源 `1.21.442.0` 匹配。测试后临时 Host 退出，配置和配对状态保持原样。

```powershell
python engines/rust/host/audit/paired-clients/profile_test.py --host <带访问控制标记的隔离Host.exe> --openssl <openssl.exe> --port <空闲基准端口> --check-readonly-management --expected-vigembus-version <本机驱动版本>
```
