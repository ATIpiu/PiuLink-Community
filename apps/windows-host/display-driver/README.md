# MttVDD 离线打包

Windows Host 识别 x64 MttVDD 的 `ROOT\MttVDD` 显示设备。打包输入目录包含同一版本的 `MttVDD.inf`、`MttVDD.dll`、微软签名的 `MttVDD.cat` 和上游 `vdd_settings.xml`。构建使用 Windows SDK SignTool 核对 INF 和 DLL 的目录成员关系，随后将四个文件和上游 MIT 许可复制进 `drivers/display`。

构建 Host MSI 时传入 `-p:PiuLinkVirtualDisplayPackage=<目录>`。`-p:VirtualDisplayLayoutTest=1` 可用上游包检查 MSI 布局，该 MSI 的启动条件会阻止安装。用 `Test-IntegratedInstaller.ps1 -PublicPreview -WithVirtualDisplay -LayoutOnly` 校验测试 MSI。在通过签名验证的 MSI 上省略 `-LayoutOnly`。

官方 24.12.24 和 25.5.2 发布同一份 x64 驱动 ZIP，25.7.23 的驱动包与控制工具内置的 x64 驱动逐文件 SHA-256 一致。它们使用与 Host 匹配的 `ROOT\MttVDD` 硬件 ID。25.7.23 的 SignPath Foundation 目录通过普通 Authenticode 校验。干净的 Windows 11 企业版 Sandbox（26100）中，非交互式 `SetupCopyOEMInfW` 返回 `0xE0000242`，Windows 日志确认发布者尚未受信任。按 `MttVDD`、`MikeTheTech` 和硬件 ID 检索 Microsoft Update Catalog 均无结果。离线静默安装仍需取得适用于目标系统的微软签名套件并在干净 Windows 上验证。

打包阶段只复制文件。后续设备安装需要验证新设备绑定、保留原有 MttVDD 实例及状态、回滚仅移除本次创建的设备，以及安装后物理桌面布局保持正确。

[上游发布](https://github.com/VirtualDrivers/Virtual-Display-Driver/releases/tag/25.7.23) · [微软驱动签名故障排查](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/troubleshooting-driver-signing-installation)
