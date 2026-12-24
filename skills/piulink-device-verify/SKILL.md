---
name: piulink-device-verify
description: PiuLink 全端真机实测与跨端联调标准手册（蜂群模式）。涵盖 Windows、Android 平板（M367FC）、macOS（arm64）、Linux（x86_64）四端环境探活、版本一致性核对、编译与单测验证、Android 真机 HUD 与 Phone Host 安全实测、跨端局域网协议探测、进程健康与 CPU/崩溃日志核查，以及统一的验收报告输出。用户要求全端联调、真机实测、验证修复或发版前实机验收时触发。
---

# PiuLink 全端真机实测与联调规范

本 Skill 用于功能修复与版本发布前的四端真机实测与跨端联调。所有结论均以真实设备、真实构建产物、真实网络端口和真实命令输出为依据。

## 1. 标准测试拓扑与工具链

| 平台 | 设备 / SSH 别名 | 地址 / 序列号 | 标准构建与校验工具 |
| --- | --- | --- | --- |
| Windows | 本机 `ATIPIU-5090` | 局域网 `192.168.1.8`（以实时 `ipconfig` 为准） | Cargo（`%USERPROFILE%\.cargo\bin`）、PowerShell 7、Node.js |
| Android | 平板 `M367FC`（`yingtian`） | ADB `04029091C2A03540` | `AndroidSdk`、Python（`C:\Users\15227\.hub\runtimes\python`）、Gradle |
| macOS | `mac`（`atipiu`） | `192.168.1.46`（arm64 / macOS 15.3.1） | Xcode CLT、`~/.cargo/bin`、`build-bundle.py` |
| Linux | `atipiu-home-lan`（`atipiu-home`） | `192.168.1.30`（x86_64） | `rustc` / `cargo`、systemd user service |

执行前先完成全端探活：

- **Android**：`adb -s 04029091C2A03540 devices -l`（确认 `device` 状态）与 `shell ip route` 获取平板 IP。
- **macOS / Linux**：`ssh -o ConnectTimeout=5 -o BatchMode=yes <别名> "hostname; uname -m"` 确认免密可达。
- **Windows**：确认局域网 IP、运行中的 PiuLink 进程及监听端口（`48989`、`48984`、`49010`、`48011`）。

## 2. 蜂群并行分工

全端联调推荐按平台并行执行，各节点职责清晰、互不冲突：

1. **Windows 节点 (`win-tester`)**：完成客户端/Host 编译检查、CLI 与核心单测、Web/官网脚本校验，并在共享板向其他节点同步本机 IP 与监听端口。
2. **Android 节点 (`android-tester`)**：构建并安装包含最新源码（含 Rust `libmoonlight-core.so`）的 APK 到 `M367FC`，执行真机功能测试、仪器测试与安全探测，并在共享板同步平板 IP。
3. **macOS 节点 (`mac-tester`)**：核对远端源码与本地一致（MD5 或 commit），执行 `apple-app` / `macos-host` 编译与单测，检查 `/Applications/PiuLink.app` 版本、CPU 占用与崩溃报告，执行跨端端口与 `/serverinfo` 实测。
4. **Linux 节点 (`linux-tester`)**：核对 `piulink-host.service` 与已安装版本，执行 Linux 端 `cargo check --offline`，作为局域网独立探针校验各端端口、HTTP 接口与 RTSP 行为。

## 3. 各端必测清单

### 3.1 编译、单测与发布元数据
- **Rust 核心**：对应修改 crate 的 `cargo check` 与 `cargo test` 零错误通过；对安全与解析逻辑（如指纹匹配、密码退避、输入包解析）保留确定性单元测试。
- **Web 与官网脚本**：对 `services/rendezvous/web.js`、`sites/downloads/src/catalog.js` 执行 `node --check` 与关键运行时断言（如断开/404 清理 `sessionStorage`、字节数与 `MiB` 描述一致）。
- **版本一致性**：核对各端“源码版本、构建产物版本、实际运行中安装版本”三者一致，及时识别旧版进程驻留。

### 3.2 Android 真机验证
- **客户端与 HUD（B323）**：在 `M367FC` 安装新版 APK，运行 `am instrument`（`LocalCursorEmulatorDeviceTest`）或真机串流切换三态 HUD（关闭 / 简单 / 详细），验证偏好双键同步恢复及 `stream.hud.detailed_log_started` 日志记录。
- **Phone Host 安全与稳定性**：启动手机被控端后从局域网对端实测：
  - 未鉴权 `GET http://<平板IP>:48989/unpair?uuid=test` 返回 `403`。
  - 明文 `rtsp://` 连接 `49010` 端口立即被拒绝断开。
  - 连续输错 5 次访问密码触发退避锁定。
  - 方向键/Delete 按键映射正确，停止服务及撤销录屏权限期间 `logcat` 无 ANR、无崩溃。

### 3.3 跨端网络与协议实测
- 从 macOS、Linux、Windows 互相探测 `48989`（HTTP）、`48984`（HTTPS）、`49010`（RTSP）、`48011`（Companion）端口可达性。
- 请求各端 `http://<IP>:48989/serverinfo`，确认返回 `HTTP 200` 且主机名、端口、状态字段正确。
- 涉及权限或加密接口时，使用真实未鉴权请求验证被控端按预期拒绝（返回 `403` 或直接断开连接）。

### 3.4 进程健康、CPU 与日志核查
- **macOS**：检查 `ps` 中 `PiuLinkHost` / `piulink-mac` CPU 与内存占用是否正常；发现单核持续满载（≥90%）时用 `sample <PID> 2 -mayDie` 采样定位忙等线程。核查 `~/Library/Logs/DiagnosticReports/PiuLinkHost-*.ips` 当前版本无新增崩溃。
- **Linux**：检查 `systemctl --user status piulink-host.service` 与 `journalctl --user -u piulink-host.service -p err`，确认无 panic / segfault / abort。
- **Android**：导出关联操作时间窗的 `logcat`，确认无 `FATAL EXCEPTION` 与 `ANR`。

## 4. 验收报告模板

每轮实测结束后统一按以下结构输出结论，全部基于真实命令输出：

1. **环境快照**：各端主机/设备、IP/序列号、源码 commit、已安装版本。
2. **通过项**：真实命令、返回码及关键输出摘要（单测计数、HTTP 状态码、端口状态）。
3. **发现的问题 / 差异项**：按影响分级记录（旧版本驻留、异常 CPU 占用、桌面端与手机端行为差异等）。
4. **验证边界**：明确列出本轮因环境限制尚未执行的项（如需要人工点击的系统权限弹窗、未接入真机的 iOS/鸿蒙端）。
