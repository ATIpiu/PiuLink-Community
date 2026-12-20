# PiuLink Client Core (Shared Native Helpers)

本目录存放供多个客户端共享的原生跨平台辅助模块（已不再包含旧版 .NET 8 `PiuLink.Client.Core` 库与测试工程）。

```text
packages/client-core/
  key-mapping/   统一键位映射目录、编辑界面与 C/QML 实现
  qt-access/     macOS / iOS 设备授权与密钥签名原生扩展（C++ / Objective-C / Objective-C++）
```

## 调用方

- **`key-mapping/`**：被 `apps/harmony-client/prepare-key-mapping.py`、`apps/ios-client/prepare-key-mapping.py` 与 `apps/macos-client/installers/build-engine.py`（通过 `prepare-qt.py`）引用。
- **`qt-access/`**：被 `apps/ios-client/prepare.py`（复用 `PLAppleDeviceKey.*`）与 `apps/macos-client/installers/build-engine.py`（通过 `prepare.py`）引用。

## 说明

- 核心纯 Rust 串流与直连逻辑已统一位于 `engines/rust/client-core`、`engines/rust/client-engine`、`engines/rust/tunnel` 和 `engines/rust/integration/*`。
- 请勿在本目录重新引入 .NET 工程或反向引用 `apps/`。
