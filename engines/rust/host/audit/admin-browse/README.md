# Windows Host 管理接口文件浏览

认证后的回环 TLS 请求可通过 `GET /api/browse` 查询盘符和目录。省略路径、空路径、斜杠或反斜杠返回 Windows 逻辑盘符。目录响应提供当前路径、上级路径以及目录项的名称、路径和类型。路径指向文件或缺失的最后一段时尝试浏览上级目录。上级路径也不可用时返回 400。Windows 目录联接保留所浏览的别名及其上级。

目录项按目录在前、文件在后的顺序排序，各组内忽略英文字母大小写。目录过滤仅返回目录，可执行过滤保留目录和 Windows 的 `.exe`、`.bat`、`.cmd`、`.com`、`.ps1` 文件。空过滤、`file`、`any` 以及未知过滤值保留目录和常规文件。这与 Sunshine 浏览处理器一致。

HTTP 响应使用原版的禁止页面嵌入响应头。路径中的 NUL 和 Windows 设备命名空间请求返回 400。无法确定可浏览目录时使用固定的 `Path is not a directory` 消息，便于界面提示。本次验收使用本机合成目录，包括 Windows 目录联接。UNC 共享、普通符号链接和拒绝访问目录仍待单独验收。

## 对照和运行验证

RustAnything 5.0.2 对固定版 Sunshine 的 C++ 浏览、过滤、响应处理器和 Simple-Web-Server 查询解析录制，再回放至 Rust 模块，29 项全部匹配。案例覆盖根目录和盘符查询、大小写、百分号解码和加号、Unicode、路径末尾斜杠、相对路径和点段、目录联接别名、不同过滤器、文件回退、单层缺失回退和多层缺失错误。

```powershell
python engines/rust/host/audit/admin-browse/verify.py --source <Sunshine源码> --json-include <nlohmann单头文件目录> --cxx <g++.exe> --cargo <cargo.exe> --rust-anything <rust-anything.exe> --output <隔离输出目录>
```

真实 HTTPS 测试使用独立 Host、证书、端口、凭据和合成目录，验证 UTF-8 中文路径、空格、加号、过滤、排序、盘符、错误响应及禁止嵌入响应头。错误凭据与未认证请求返回 401。原配对串流请求收到协议级 404，确认此接口属于回环管理入口。测试前后隔离 Host 的配对状态字节相同。

```powershell
python engines/rust/host/audit/paired-clients/profile_test.py --host <带访问控制标记的隔离Host.exe> --openssl <openssl.exe> --port <空闲基准端口> --check-browse
```
