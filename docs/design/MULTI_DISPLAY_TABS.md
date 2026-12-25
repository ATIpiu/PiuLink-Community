# PiuLink 桌面三端多屏一体化标签栏美术与交互规范

本文档定义 PiuLink 桌面控制端（Windows / macOS / Linux）在远端被控主机拥有多块屏幕（`display_count >= 2`）时的**一体化多屏标签栏（Multi-Display Tab Bar）**视觉语言、几何尺寸、交互状态机与三端原生渲染落地方案。

整体美学融合 **Windows Terminal 标题栏相连叶签（Connected Titlebar Leaf Tabs）** 的沉浸空间秩序感与 **UU远程（UIU）多屏分段胶囊（Segmented Display Capsule）** 的高频直觉切屏体验，统一延续 PiuLink **Plan B · Mist-Teal IDE Glass & Matte Dark** 色彩体系。

---

## 1. 核心设计原则

1. **多屏即开即见，单屏零干扰退化**
   - 当远端采集屏幕数 `display_count >= 2` 且会话进入播放态时，串流窗口顶部自动呈现多屏标签栏，无需点开二级菜单即可一眼识别当前屏幕并一键热切换。
   - 当远端仅有一块屏幕（`display_count <= 1`）时，自动隐藏多屏 Tab 组件：Windows 保持极简品牌标题栏，macOS 保持 `56 × 12 px` 顶部细胶囊把手，Linux 将 `top_bar_height` 归零以释放 100% 纯净画面视口。
2. **零画面遮挡与 1:1 坐标归一化**
   - **窗口模式**：Windows 复用 `44 px` DWM 自定义标题栏；Linux 启用 `36 px` 独立停靠顶栏（将视频视口与指针归一化基准向下偏移 `36 px`）；macOS 采用贴合顶沿的 `34 px` 轻薄 HUD 毛玻璃舱，确保远端桌面顶部的浏览器标签页或系统菜单栏不产生误触与坐标偏移。
   - **全屏模式**：视频画面 100% 铺满物理显示器；指针移至屏幕顶部居中热区滑出 **Mist-Teal 毛玻璃悬浮控制舱**，左侧直接内嵌多屏分段胶囊。
3. **稳定编号与无中断乐观反馈（Optimistic Pending & Hot-Apply）**
   - 屏幕列表统一按固定的 `(capture_index, device_id)` 升序排列，切屏前后标签位置与 `1..9` 编号恒定不跳变。
   - 点击目标屏幕标签或按下快捷键后，目标标签立即呈现冰川青呼吸边框（Pending Switch），无中断热切屏与 IDR 关键帧同步完成后锁定激活态并弹出轻量提示胶囊。

---

## 2. 统一色彩与材质 Token（Plan B Mist-Teal & Matte Dark）

| 语义角色 | 色值（HEX / RGBA） | 适用场景与视觉表现 |
| --- | --- | --- |
| `Titlebar Matte Base` | `#101113` | Windows DWM 自定义标题栏 / Linux 窗口停靠顶栏深雾底色 |
| `Floating Glass Pod` | `#16222B` (`88%–92%` Alpha) | 全屏顶部悬浮控制舱与 macOS `NSVisualEffectMaterialHUDWindow` 毛玻璃底 |
| `Glass Rim Hairline` | `#374149` / `rgba(255,255,255,0.14)` | 悬浮控制舱 `1 px` 玻璃边缘高光与顶栏底部分隔细线 `#2E3138` |
| `Active Leaf Fill` | `#22272E`（Win/Linux）/ `#26323D`（macOS） | 窗口态激活屏幕相连叶签背景，与下方画面视口自然衔接 |
| `Glacier Accent Bar` | `#8EC5D0` | 激活叶签底部 `2 px` 冰川青高亮光条、全屏激活胶囊填充与切换等待脉冲描边 |
| `Inactive Tab Hover` | `#1D2229` | 未激活屏幕标签悬停圆角底色（平滑过渡，无外框干扰） |
| `Tab Breathing Divider` | `#2E3138` (`1 × 14 px`) | 相邻两个未激活叶签之间的呼吸感细竖线（激活叶签两侧自动消隐） |
| `Capsule Recessed Track` | `#101820` | 全屏悬浮舱左侧多屏分段胶囊内凹轨道底色（内边距 `3 px`） |
| `Primary Text / On-Glacier` | `#F4F4F6` / `#0F1C22` | 激活标签高对比主文字（SemiBold 600）/ 冰川青实心胶囊前景深墨字 |
| `Muted Tab Text` | `#9E9FA7` → Hover `#E6ECF2` | 未激活标签文字与显示器线框图标颜色 |
| `Emerald Primary Core` | `#30D158` | 串流在线状态圆点与主屏微缩显示器图标核心标记 |

---

## 3. 几何规格与响应式折叠策略

### 3.1 窗口模式：Windows Terminal 相连叶签（Connected Leaf Tabs）
- **高度与圆角**：
  - Windows DWM 标题栏总高 `44 px`（按窗口 DPI 线性缩放），叶签高 `36 px`（顶部预留 `8 px` 窗口缩放与贴边拖拽区），上左/上右圆角 `8 px`，底部直连视口顶边并内嵌 `2 px` `#8EC5D0` 冰川青光条。
  - Linux 停靠顶栏总高 `36 px`，叶签高 `31 px`（顶部留 `5 px` 呼吸间距），底边无缝汇入视频视口分界线。
  - macOS 窗口顶沿轻薄 HUD 毛玻璃条高 `34 px`，圆角 `11 px`，右侧附 `⋯` 展开完整工具栏按钮。
- **三级自适应宽度折叠**：
  1. **宽裕档（单签 ≥ 148 px）**：`[显示器图标] 1 · 主屏 (2560×1440)` / `[显示器图标] 屏幕 1 · 型号`
  2. **标准档（单签 92–147 px）**：`[显示器图标] 屏幕 1 ★` / `[显示器图标] 屏幕 2`
  3. **紧凑档（单签 40–91 px）**：`[1★]` `[2]` `[3]` 编号胶囊
- **多屏溢出（> 5 块屏幕或超窄窗口）**：始终保留当前激活/目标屏幕可见，并在末位展示 `⋯` / `+N ▾` 更多屏幕入口，点击直接展开完整屏幕列表。
- **原生窗口拖拽兼容**：叶签与按钮区域命中测试返回客户端交互区（如 Win32 `HTCLIENT`），叶签右侧至控制按钮之间的留白区域保持原生标题栏拖拽与双击最大化（`HTCAPTION`）。

### 3.2 全屏模式：UU远程风格多屏分段胶囊（Segmented Display Capsule）
- 指针移至屏幕顶部居中 `12–14 px` 热区时，滑出高 `36–42 px` 的 Mist-Teal 毛玻璃悬浮控制舱。
- 控制舱左侧内嵌 `#101820` 内凹胶囊槽，内部横向排列 `[屏幕 1 ★]` `[屏幕 2]`（3 屏以上自动切换为 `[1★]` `[2]` `[3]` `[4]` 紧凑分段），激活项以 `#8EC5D0` 高亮填充，右侧紧接「退出全屏 · 串流控制/HUD · 断开连接」。

---

## 4. 快捷键与三端原生渲染对齐

| 平台 | 渲染管线与载体 | 屏幕列表同步链路 | 快速切屏热键 |
| --- | --- | --- | --- |
| **Windows** | `windows-player` Win32 GDI 双缓冲自绘 DWM 标题栏 + 全屏顶部悬浮舱 | `windows-client` 进入 `playing` 即主动推送 `displayMenuSnapshot`，切屏后实时回推 | `Ctrl + Alt + Shift + 1..9` |
| **macOS** | `PiuLinkStream` Cocoa `NSVisualEffectView` + Retina 矢量 `PLDisplayTabChipView` | `piulink-mac` Unix Socket 下发 `setDisplays` ↔ 监听 `selectDisplay` 调 Companion 热切 | `Ctrl + Option + Shift + 1..9` |
| **Linux** | `piulink-linux-player` 纯 Rust BGRX32 停靠式顶栏（`36 px` 视口偏移）+ 全屏悬浮舱 | `piulink-linux-client` 启动与切屏后自动推送 `setDisplays` ↔ 监听 `selectDisplay` | `Ctrl + Alt + Shift + 1..9` |

> 采用三修饰键组合 `Ctrl + Alt/Option + Shift + 1..9`（与现有 `Ctrl+Alt+Shift+O/S/F/Z/Q` 体系一致），确保远端浏览器、IDE 与终端内的 `Ctrl+1..9` / `Alt+1..9` 常用切标签快捷键 100% 透传无冲突。
