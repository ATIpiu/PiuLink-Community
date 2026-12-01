# MttVDD 离线打包

Windows Host 识别 x64 MttVDD 的 `ROOT\MttVDD` 显示设备。打包输入目录包含同一版本的 `MttVDD.inf`、`MttVDD.dll`、微软签名的 `MttVDD.cat` 和上游 `vdd_settings.xml`。构建使用 Windows SDK SignTool 核对 INF 和 DLL 的目录成员关系，随后将四个文件和上游 MIT 许可复制进 `drivers/display`。

构建 Host MSI 时传入 `-p:PiuLinkVirtualDisplayPackage=<目录>`。`-p:VirtualDisplayLayoutTest=1` 可用上游包检查 MSI 布局，该 MSI 的启动条件会阻止安装。用 `Test-IntegratedInstaller.ps1 -PublicPreview -WithVirtualDisplay -LayoutOnly` 校验测试 MSI。在通过签名验证的 MSI 上省略 `-LayoutOnly`。

官方 24.12.24 和 25.5.2 发布同一份 x64 驱动 ZIP，25.7.23 的驱动包与控制工具内置的 x64 驱动逐文件 SHA-256 一致。它们使用与 Host 匹配的 `ROOT\MttVDD` 硬件 ID。25.7.23 的 SignPath Foundation 目录通过普通 Authenticode 校验。干净的 Windows 11 企业版 Sandbox（26100）中，非交互式 `SetupCopyOEMInfW` 返回 `0xE0000242`，Windows 日志确认发布者尚未受信任。按 `MttVDD`、`MikeTheTech` 和硬件 ID 检索 Microsoft Update Catalog 均无结果。离线静默安装仍需取得适用于目标系统的微软签名套件并在干净 Windows 上验证。

包含该驱动的 Host MSI 在首次安装和修复时查询 MttVDD。已存在的驱动与启停状态由原安装方或用户管理。干净系统上，安装动作先通过 Windows 非交互导入指定的 INF，然后只为新建的 `ROOT\DISPLAY\PIULINK` 绑定该 INF 并等待适配器启动。安装事务记录新实例，失败时只回滚本次创建且仍带有 PiuLink 标识的设备。完整卸载只处理 PiuLink 自己的设备。导入成功的 INF 可能留在 Windows 驱动存储，供后续安装复用。

固定的 25.7.23 源码从厂商注册表值 `VDDPATH` 读取配置目录，默认使用 `C:\VirtualDisplayDriver`。没有配置文件或旧版 `option.txt` 时，驱动以一个虚拟显示和内置分辨率启动。MSI 沿用这套默认行为，附带的 XML 可供管理员后续配置。 [固定版 VDD 配置与默认显示逻辑](https://github.com/VirtualDrivers/Virtual-Display-Driver/blob/d437ebc9b44a14ce6e5cc9c8b7f6beb08d6faf77/Virtual%20Display%20Driver%20%28HDR%29/MttVDD/Driver.cpp#L1492-L1708)

评审带微软签名的首个候选包时，在空白 Windows x64 上核对安装和修复只创建一个适配器，设备问题代码为零，桌面出现可采集的虚拟显示。另测安装失败回滚、旧版升级、有预装或已停用 MttVDD 时的行为。显示模式和物理屏布局仍需在这一轮实机核对。

[上游发布](https://github.com/VirtualDrivers/Virtual-Display-Driver/releases/tag/25.7.23) · [微软驱动签名故障排查](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/troubleshooting-driver-signing-installation)
