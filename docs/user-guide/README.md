# PiuLink 官方用户文档与知识库

欢迎使用 **PiuLink**——全端纯 Rust 跨平台远程桌面与游戏串流工具。你可以从手机、平板、电视或另一台电脑连接自己的电脑，远程使用桌面与应用，也可以用手柄、键鼠或触控板玩游戏；Windows 被控端还支持生成一次性网页链接（`/piulink/web`），供临时免安装控制或远程演示使用。

> **官网下载**：[https://blog.atipiu.org/piulink/](https://blog.atipiu.org/piulink/) · **GitHub 发布页**：[ATIpiu/PiuLink-Community Releases](https://github.com/ATIpiu/PiuLink-Community/releases)

## 文档导航

1. **[快速入门与安装指南](quickstart.md)**
   - Windows、macOS、Linux、Android、iOS、HarmonyOS 六端安装包说明、首次安装与权限设置、WebView2 离线安装方案，以及升级与彻底卸载。
2. **[连接、配对与安全授权](connection-and-security.md)**
   - 局域网自动发现、公网 P2P 邀请直连、多打洞服务器竞速、网页免安装临时控制/远程演示（`/piulink/web`）边界、设备证书与主机连接密码授权流程。
3. **[串流控制与进阶功能](streaming-and-features.md)**
   - 画面与码率调节、超级屏虚拟显示器与 DP 唤醒恢复、远端麦克风回传、文件互传、持久化远程终端与 Windows 串流快捷控制。
4. **[故障排查与自助诊断](troubleshooting.md)**
   - 首帧超时、TLS 证书不符重配、`os error 997`、`0x80070643`、独立 Sunshine 冲突等高频问题排查，以及各端一键上传 20 位诊断回执（支持双端联合排查）与 CLI 自检。
5. **[常见问题解答（FAQ）](FAQ.md)**
   - 端口说明（`48989`/`48011`/`48012`）、网页端能力边界、WebView2 离线处理、账号与隐私、P2P 穿透条件、开源许可等高频问题。
