# Windows Host UUID 核对

固定源为 Sunshine `14ffa6fdaa53f7b51512be2b3d24f3939695403c` 和当前 Windows 补丁。搜索 `uuid_util`、`uuid_t` 和 `uuid.h` 后，Windows 实际调用都走 `generate().string()`。

| 原版调用位置 | 行为 | Rust 运行路径 |
| --- | --- | --- |
| `src/httpcommon.cpp:51` | `FRESH_STATE` 为临时证书名和 Host 创建 ID | Rust 以调用方指定的独立 profile 作为隔离边界。该目录缺少状态时由 `Identity::open` 分配新 ID。 |
| `src/nvhttp.cpp:246`、`:262` | 状态文件缺失或旧文件缺少 `root.uniqueid` 时生成 Host ID | `Identity::open` 在文件缺失时生成 ID。已有文件缺少身份字段时返回错误，保留原状态供恢复。 |
| `src/nvhttp.cpp:281` | 旧证书列表转成具名配对条目时分配 ID | `paired_clients::migrate_legacy` 按证书去重后为新增条目分配 ID，保留现有具名条目。 |
| `src/nvhttp.cpp:325` | 为新配对证书创建具名 ID | `Identity::authorize_named` 只在新增证书时分配 ID，同一已配对证书保留条目。 |

原版对随机字节的索引 7 和 9 执行 `& 0x2f` 和 `& 0x9f`。Rust 使用锁定的 `uuid` 1.29.3，通过 Windows 系统随机源生成 RFC v4，在索引 6 和 8 设置版本与变体。原版 `util::Hex` 输出内存顺序的大写十六进制，Rust 新 ID 是小写。两边都用 8-4-4-4-12 分段。

保存的 Host 和具名配对 ID 以字面值保留。Windows bootstrap 为验证读取 UUID 值，随后继续使用原有文本。管理端启用和移除按完整 ID 字符串精确匹配，同一证书的授权按 DER 比较。Rust 的 UUID 类型按 16 个字节判断值相等，大小写不同的文本解析后可表示同一个值。这和管理端针对已有 ID 的字符串匹配是两个调用点。

原版联合体的 `operator==`、`operator<` 和 `operator>` 在 Windows 调用链均无外部使用。配对列表保持插入或导入顺序。原比较器按两个小端 `uint64_t` 顺次比较。Rust `Uuid` 的类型顺序按字节比较，`[01,00]` 与 `[00,01]` 的顺序可与原实现相反，Windows 配对列表未引入这种排序。

```powershell
python audit/uuid/verify.py --source $patchedSunshine --cxx $gpp --cargo $cargo --output $scratch
cargo test --locked --offline --release --bin piulink-stream-host bootstrap::tests
```

2026-12-01 在 Windows x64 用实际固定头文件编译并运行了诊断。结果确认两处旧掩码、大小写差异、旧文本可解析、两段排序反例和 128 个新样本的 v4 变体及无重复。唯一性结论限于这些样本。五项 bootstrap 测试通过，包括保留旧 Host 身份和损坏文件拒绝。

[配对导入](../paired-clients/README.md)的 14 项 RustAnything 回放验证新增 ID 唯一、v4 和序列化后保留，比较时按插入顺序替换各端随机 ID。扩展的 23 项回放包含 9 项管理操作，其中错误大小写的 ID 不命中。两个已有回放的收据均为全通过、零跳过。
