# Module Context

上级上下文：../AGENTS.md

维护规则：
修改本文件后，必须检查上级上下文中对本模块的职责、路径、边界和引用是否仍然准确。
如果仍然准确，不修改上级；如果已经失真，只修改受影响部分，并继续向上检查直到根 AGENTS.md。

## 模块职责

跨平台共享的纯 Rust 业务基础库（MIT），承接客户端/被控端共用逻辑、界面状态模型、设置体系与遥测基础设施。

## 关键目录与入口

- `piulink-host-core/`：Host 核心逻辑，含配对证书、显示拓扑与窗口恢复（入口：`src/display_topology/mod.rs`）
- `piulink-client-app/`：客户端应用层状态与通用模型
- `piulink-matte-ui/`：桌面端磨砂玻璃 UI 设计模型与共享界面组件逻辑
- `piulink-settings/`：跨平台 v2 统一设置 Schema、6 层隔离模型、稀疏继承合并与原子持久化（独立 workspace）
- `piulink-telemetry/`：无锁遥测、敏感信息脱敏、滚动 JSONL 日志与零分配崩溃槽

## 局部规则与边界

- 保持平台无关或最小平台抽象；底层音视频采编与网络传输归 [engines/rust/CONTEXT.md](../engines/rust/CONTEXT.md)，平台打包与原生壳归 [apps/CONTEXT.md](../apps/CONTEXT.md)。
- `piulink-settings` 使用独立 `[workspace]` 标记，运行测试时需显式指定其 `Cargo.toml`。
- 遥测与日志必须经 `piulink-telemetry` 脱敏，禁止落盘凭据、令牌或配对密钥。

## 局部命令

```sh
cargo test -p piulink-host-core -p piulink-client-app -p piulink-matte-ui -p piulink-telemetry
cargo test --manifest-path crates/piulink-settings/Cargo.toml
```

## 下一级上下文

- 显示拓扑与窗口恢复核心：[piulink-host-core/src/display_topology/mod.rs](piulink-host-core/src/display_topology/mod.rs)
- 设置 Schema：[piulink-settings/schema](piulink-settings/schema)
- 协议契约：[contracts/companion-v1.json](../contracts/companion-v1.json)
