# Module Context

上级上下文：../AGENTS.md

维护规则：
修改本文件后，必须检查上级上下文中对本模块的职责、路径、边界和引用是否仍然准确。
如果仍然准确，不修改上级；如果已经失真，只修改受影响部分，并继续向上检查直到根 AGENTS.md。

## 模块职责

集中维护跨平台质检、版本同步、统一发版、增量更新索引签名、官网同步与客服知识库同步脚手架。

## 关键入口

- **质量与架构检查**：`Check-Project.ps1`（全端总入口）、`Check-Architecture.ps1`、`Check-PackageSizes.ps1`
- **版本与发布**：`Bump-Version.ps1`、`Publish-Release.ps1`、`build-linux-deb.py`、`Get-VerifiedAndroidRelease.ps1`
- **增量更新目录与签名**：`update-release-catalog.py`（生成分块索引、更新 `updates/channels.json` 并验证离线 Ed25519 签名）
- **公开面与归档**：`Publish-PublicSurfaces.ps1`、`sync-public-surfaces.py`、`archive-quark-release.cjs`
- **文档与客服同步**：`Sync-SupportKnowledge.ps1`（同步知识库到 `../piulink-support/knowledge/` 与远端主机）
- **专项子目录**：`brand/`（品牌资源生成）、`nat-sim/`（NAT 打洞模拟测试）

## 局部规则与边界

- 本目录只放跨平台自动化脚本，不放业务运行时代码；各平台具体安装包脚本留在 [apps/CONTEXT.md](../apps/CONTEXT.md)。
- Windows 环境执行 PowerShell 7 / Python 脚本前，按 [ops/LOCAL_ENV.md](../ops/LOCAL_ENV.md) 确认工具链已前置到 `PATH`。
- 已发布的 Release tag 保持不可变，重新打包统一通过 `Bump-Version.ps1` 递增语义化版本号。

## 局部命令

```powershell
pwsh ./tools/Check-Project.ps1
python tools/update-release-catalog.py --local-dir <目录> --require-signature v<版本>
pwsh ./tools/Publish-PublicSurfaces.ps1
```

## 下一级上下文

- 完整发版手册：[skills/piulink-release/SKILL.md](../skills/piulink-release/SKILL.md)
- 瘦身与发布标准：[docs/PACKAGE_SLIMMING.md](../docs/PACKAGE_SLIMMING.md) · [docs/PUBLICATION.md](../docs/PUBLICATION.md)
- 增量更新说明：[updates/README.md](../updates/README.md)
