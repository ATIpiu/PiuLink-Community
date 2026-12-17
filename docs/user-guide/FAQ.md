# PiuLink 常见问题解答（FAQ）

### 1. PiuLink 使用需要注册账号或付费吗？
不需要。PiuLink 局域网直连无需账号，也不经过音视频中转服务器；个人非商业使用遵循 **PolyForm Noncommercial 1.0.0** 开源许可（GPLv3 及第三方组件沿用各自许可）。

### 2. PiuLink 默认使用哪些端口？可以修改吗？
- 默认串流基础端口为 **`48989`**（及其衍生媒体端口），设备证书与授权控制端口为 **`48011`**。
- 如遇端口冲突或需要自定义端口，可在 Windows 被控端执行 `piulink-host set-port <新端口>` 并重启服务。

### 3. 首次连接需要怎么授权配对？
PiuLink 采用 **TCP `48011` 设备证书 + 主机连接密码** 同步弹窗授权机制：连接时被控端可直接点「允许本次」，或由控制端直接输入主机连接密码自动通过（连续输错 3 次自动退出）。

### 4. 为什么「永久信任」和「公网 P2P 直连」按钮无法开启？
为防止未设防主机暴露在公网，PiuLink 强制要求**必须先设置主机连接密码**，才允许开启公网 P2P 直连与设备永久信任。

### 5. 官网下载和 GitHub 下载有什么区别？
文件完全一致。官网（`https://blog.atipiu.org/piulink/`）默认通过 CDN 镜像加速下载并校验安装包 SHA-256，同时旁附 GitHub Releases 原始链接。

### 6. 远程串流会上传我的屏幕画面或个人文件吗？
不会。所有桌面音视频流、键鼠控制与文件互传均在你的设备之间点对点（局域网或 P2P 加密隧道）直接传输，服务端不接触也不存储任何画面或文件内容。

### 7. PiuLink 支持哪些平台？支持鸿蒙（HarmonyOS）吗？
PiuLink 已覆盖 **Windows、macOS、Linux、Android、iOS 与 HarmonyOS（鸿蒙原生版）** 六端，均可在官网（`https://blog.atipiu.org/piulink/`）或 GitHub Releases（`ATIpiu/PiuLink-Community`）下载最新安装包（鸿蒙版提供 `.hap` 安装包）。
