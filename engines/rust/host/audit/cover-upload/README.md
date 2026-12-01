# Windows Host 管理接口封面上传

认证后的回环 HTTPS 请求可通过 `POST /api/covers/upload` 提交 JSON。请求带 `key`，封面来源为 `data` 中的 Base64 PNG 或原版界面生成的 `url`。成功响应返回 `status: true` 和封面路径，应用目录使用该路径时，管理端数字索引和配对客户端应用 ID 都可读取封面。请求沿用管理端认证、同源检查和 CSRF 令牌检查。

网络来源限于 `https://images.igdb.com/igdb/image/upload/t_cover_big_2x/<slug>.png`。标识由 ASCII 字母、数字、连字符或下划线组成。WinHTTP 连接固定域名和端口 443，通过 Windows 验证 TLS 证书，并禁用代理、重定向、自动认证和 Cookie。只接受 200 响应和最多 2 MiB 图片内容。带额外主机、非 HTTPS 协议、自定义端口、查询或超出路径格式的地址返回 400。[微软 WinHTTP 选项说明](https://learn.microsoft.com/en-us/windows/win32/winhttp/option-flags)

Rust 校验 PNG 签名、尺寸、数据块边界及结束块后，写入封面目录中的临时文件，再原子替换目标。文件名沿用原版的百分号转义，并拒绝 Windows 保留设备名或重解析点目标。失败时保留已有封面。原版 C++ 在 Windows 的内嵌上传对测试 PNG 做了文本换行转换，69 字节变为 71 字节。原版下载在请求前打开目标文件，失败时可截断旧封面。这两处采用二进制写入和验证后替换。

## 对照和运行验证

RustAnything 5.0.2 直接录制固定版 Sunshine 的上传处理器，比较正常内嵌 PNG、两种键名、缺失和空键、拒绝非官方来源，以及合成 IGDB 成功与失败的 8 项 HTTP 响应。8 项全部匹配。保存字节和失败后的旧文件由夹具另行核对。合成下载隔离了网络传输，Host 单测覆盖 URL 校验、200 状态限制、重定向错误和响应体大小上限。

```powershell
python engines/rust/host/audit/cover-upload/verify.py --source <Sunshine源码> --json-include <nlohmann单头文件目录> --cxx <g++.exe> --cargo <cargo.exe> --rust-anything <rust-anything.exe> --output <隔离输出目录>
```

隔离 Windows Host 使用临时用户数据、配对、管理凭据和端口。HTTPS 验证了同源请求、有效和错误令牌、空凭据、正文上限、超出原管理接口 12 KiB 上限的有效图片、格式和来源拒绝。通过 Windows 只共享读文件句柄制造替换失败，确认旧封面和应用目录保留，临时文件被清理。更换后，数字索引和原测试应用 ID 都读到正确字节。本轮实际 IGDB HTTPS 联机仍待验收。

```powershell
python engines/rust/host/audit/paired-clients/profile_test.py --host <带访问控制标记的隔离Host.exe> --openssl <openssl.exe> --port <空闲基准端口> --check-cover-upload
```
