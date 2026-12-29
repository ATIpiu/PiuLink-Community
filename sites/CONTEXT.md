# Module Context

上级上下文：../AGENTS.md

维护规则：
修改本文件后，必须检查上级上下文中对本模块的职责、路径、边界和引用是否仍然准确。
如果仍然准确，不修改上级；如果已经失真，只修改受影响部分，并继续向上检查直到根 AGENTS.md。

## 模块职责

维护 PiuLink 官方下载站（React 19 + Vite 8 + GSAP）与公开下载面数据一致性校验。

## 关键目录与入口

- `downloads/`：官网前端工程（部署至 `https://blog.atipiu.org/piulink/` 与 GitHub Pages）
  - `src/Experience.jsx`：核心产品展示与版本更新摘要页面
  - `tools/release-integrity.mjs`：`prebuild` 阶段校验发布版本与下载链接完整性
  - `tools/check-seo.mjs`：站点 SEO 与元信息校验

## 局部规则与边界

- 任意平台发布新 GitHub Release 后，必须通过仓库根 `pwsh ./tools/Publish-PublicSurfaces.ps1` 同步官网与根 `README.md`，有重要变更时一并更新 `downloads/src/Experience.jsx` 摘要。
- 发布同步后需确认 `website.yml` 与 live SEO 检查（`check-live-seo.mjs` / `check:seo`）双端通过。
- 仅面向公开用户展示，不写入私有邀请、内网地址或运维凭据。
- 宣传视频/动效工程归 [promo/AGENTS.md](../promo/AGENTS.md)，不放在本目录。

## 局部命令

```sh
cd sites/downloads
npm run build
npm run check:seo
```

## 下一级上下文

- 公开面同步脚本：[tools/CONTEXT.md](../tools/CONTEXT.md)
- 完整发版上线闭环：[skills/piulink-release/SKILL.md](../skills/piulink-release/SKILL.md)
