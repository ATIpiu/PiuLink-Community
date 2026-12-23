/*
 * PiuLink for HarmonyOS
 * 远程终端 / SSH 页面 — 查询主机 Companion /v1/ssh 状态、一键复制 SSH 命令与快捷连接
 */

import { common, ConfigurationConstant } from '@kit.AbilityKit';
import { pasteboard } from '@kit.BasicServicesKit';
import { fileIo } from '@kit.CoreFileKit';
import { AppNav } from '../common/AppNav';
import { Logger } from '../common/Logger';
import { AppColors, AppShadows, AppSizes, AppSpacing } from '../common/Theme';
import { DEFAULT_COMPANION_PORT } from '../service/HostCompanionService';
import { HttpClient, HttpClientConfig, HttpResponse } from '../utils/HttpClient';
import { formatAddressForUrl } from '../utils/NetHelper';
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { ToastQueue } from '../utils/ToastQueue';

const TAG = 'TerminalPage';
const DEFAULT_SSH_PORT = 22;
const SAFE_SSH_USERNAME_RE = /^[A-Za-z0-9._-]+$/;

export interface TerminalPageParams {
  computerUuid: string;
  computerName: string;
  host: string;
  companionPort: number;
  serverCert?: string;
}

interface HostSshStatusResponse {
  enabled?: boolean;
  port?: number;
  username?: string;
  address?: string;
  platform?: string;
  error?: string;
}

type SshLoadState = 'loading' | 'ready' | 'disabled' | 'error';

function normalizePinnedCert(serverCert?: string): string | undefined {
  if (!serverCert) {
    return undefined;
  }
  const cleaned = serverCert
    .replace(/-----BEGIN CERTIFICATE-----/g, '')
    .replace(/-----END CERTIFICATE-----/g, '')
    .replace(/\s+/g, '');
  return cleaned.length > 0 ? cleaned : undefined;
}

@Component
struct TerminalPage {
  @StorageProp('topSafeHeight') topSafeHeight: number = 56;

  @State computerUuid: string = '';
  @State computerName: string = '目标主机';
  @State host: string = '';
  @State companionPort: number = DEFAULT_COMPANION_PORT;
  private serverCert?: string = undefined;

  @State loadState: SshLoadState = 'loading';
  @State isBusy: boolean = false;
  @State sshEnabled: boolean = false;
  @State sshPort: number = DEFAULT_SSH_PORT;
  @State sshUsername: string = '';
  @State sshAddress: string = '';
  @State sshPlatform: string = '';
  @State statusMessage: string = '正在查询主机 SSH 服务状态...';
  @State private isDarkMode: boolean = false;
  private disposed: boolean = false;

  aboutToAppear(): void {
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      this.isDarkMode = ctx?.config?.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
    } catch (_e) {
      this.isDarkMode = false;
    }
    try {
      const params = AppNav.topParams<TerminalPageParams>();
      if (params) {
        this.computerUuid = params.computerUuid || '';
        this.computerName = params.computerName || params.host || '目标主机';
        this.host = params.host || '';
        this.sshAddress = this.host;
        this.companionPort = params.companionPort > 0 ? params.companionPort : DEFAULT_COMPANION_PORT;
        this.serverCert = params.serverCert;
      }
    } catch (err) {
      Logger.warn(TAG, `读取路由参数失败: ${(err as Error).message}`);
    }
    this.querySshStatus();
  }

  aboutToDisappear(): void {
    this.disposed = true;
  }

  private buildMtlsConfig(): HttpClientConfig {
    const pinnedCert = normalizePinnedCert(this.serverCert);
    const filesDir = PreferencesUtil.getFilesDir();
    const headers: Record<string, string> = {
      'Accept': 'application/json'
    };
    if (!pinnedCert) {
      throw new Error('缺少主机钉扎证书，已拒绝不安全的 Companion 连接');
    }
    if (!filesDir) {
      throw new Error('缺少客户端证书目录，无法建立 mTLS Companion 连接');
    }
    const clientCertPath = `${filesDir}/client_cert.pem`;
    const clientKeyPath = `${filesDir}/client_key.pem`;
    try {
      if (!fileIo.accessSync(clientCertPath) || !fileIo.accessSync(clientKeyPath)) {
        throw new Error('缺少客户端证书或私钥，已拒绝 Companion 连接');
      }
    } catch (err) {
      const msg = (err as Error).message || '缺少客户端证书或私钥';
      throw new Error(msg.includes('客户端证书') ? msg : '缺少客户端证书或私钥，已拒绝 Companion 连接');
    }
    return {
      connectTimeout: 4000,
      transferTimeout: 8000,
      pinnedCert: pinnedCert,
      skipServerValidation: false,
      clientCertPath: clientCertPath,
      clientKeyPath: clientKeyPath,
      headers: headers
    };
  }

  private async querySshStatus(): Promise<void> {
    if (this.disposed || this.isBusy) {
      return;
    }
    if (!this.host) {
      this.loadState = 'error';
      this.statusMessage = '缺少有效的主机地址';
      return;
    }

    this.isBusy = true;
    this.loadState = 'loading';
    this.statusMessage = '正在通过 mTLS 查询主机 /v1/ssh ...';

    const port = this.companionPort > 0 ? this.companionPort : DEFAULT_COMPANION_PORT;
    const url = `https://${formatAddressForUrl(this.host)}:${port}/v1/ssh`;

    try {
      const response: HttpResponse = await HttpClient.requestRaw(
        url,
        'GET',
        undefined,
        this.buildMtlsConfig()
      );
      if (this.disposed) {
        return;
      }

      if (response.statusCode === 200 && response.body) {
        const parsed = JSON.parse(response.body) as HostSshStatusResponse;
        const enabled = parsed.enabled !== false;
        this.sshEnabled = enabled;
        this.sshPort = parsed.port && parsed.port > 0 ? parsed.port : DEFAULT_SSH_PORT;
        this.sshUsername = parsed.username ? parsed.username.trim() : '';
        this.sshAddress = parsed.address && parsed.address.trim().length > 0
          ? parsed.address.trim()
          : this.host;
        this.sshPlatform = parsed.platform ? parsed.platform.trim() : '';

        if (enabled) {
          this.loadState = 'ready';
          this.statusMessage = '主机 SSH 服务已就绪，可复制命令或发起快速连接';
        } else {
          this.loadState = 'disabled';
          this.statusMessage = parsed.error || '主机未启用 SSH 服务，请在主机端开启 OpenSSH 后刷新';
        }
      } else if (response.statusCode === 404) {
        this.sshEnabled = false;
        this.loadState = 'disabled';
        this.statusMessage = '当前主机版本未提供 /v1/ssh 接口或未开启 SSH 服务';
      } else {
        this.sshEnabled = false;
        this.loadState = 'error';
        this.statusMessage = `查询失败 (HTTP ${response.statusCode})`;
      }
    } catch (err) {
      if (this.disposed) {
        return;
      }
      this.sshEnabled = false;
      this.loadState = 'error';
      this.statusMessage = `连接主机失败: ${(err as Error).message || '网络异常'}`;
      Logger.warn(TAG, `querySshStatus failed: ${this.statusMessage}`);
    } finally {
      if (!this.disposed) {
        this.isBusy = false;
      }
    }
  }

  private shellSingleQuote(value: string): string {
    return `'${value.replace(/'/g, `'\\''`)}'`;
  }

  private getValidatedUsername(): string {
    const rawUser = this.sshUsername.trim();
    if (rawUser.length === 0) {
      return '';
    }
    return SAFE_SSH_USERNAME_RE.test(rawUser) ? rawUser : '';
  }

  private getSshCommand(): string {
    const addr = (this.sshAddress || this.host || '127.0.0.1').trim();
    const validUser = this.getValidatedUsername();
    const target = validUser.length > 0 ? `${validUser}@${addr}` : addr;
    const rawPort = Math.floor(this.sshPort);
    const port = rawPort > 0 && rawPort <= 65535 ? rawPort : DEFAULT_SSH_PORT;
    return `ssh ${this.shellSingleQuote(target)} -p ${port}`;
  }

  private getSshUri(): string {
    const addr = formatAddressForUrl((this.sshAddress || this.host || '127.0.0.1').trim());
    const validUser = this.getValidatedUsername();
    const userPart = validUser.length > 0 ? `${encodeURIComponent(validUser)}@` : '';
    const rawPort = Math.floor(this.sshPort);
    const port = rawPort > 0 && rawPort <= 65535 ? rawPort : DEFAULT_SSH_PORT;
    return `ssh://${userPart}${addr}:${port}`;
  }

  private async copySshCommand(): Promise<void> {
    const cmd = this.getSshCommand();
    try {
      const data = pasteboard.createData(pasteboard.MIMETYPE_TEXT_PLAIN, cmd);
      const board = pasteboard.getSystemPasteboard();
      await board.setData(data);
      ToastQueue.show({ message: `已复制: ${cmd}`, duration: 1800 });
    } catch (_err) {
      ToastQueue.show({ message: '复制到剪贴板失败', duration: 1800 });
    }
  }

  private async quickConnectSsh(): Promise<void> {
    const uri = this.getSshUri();
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      await ctx.startAbility({
        action: 'ohos.want.action.viewData',
        uri: uri
      });
    } catch (_err) {
      await this.copySshCommand();
      ToastQueue.show({
        message: '未检测到系统 SSH 客户端，已为你复制连接命令到剪贴板',
        duration: 2400
      });
    }
  }

  private getStatusBadgeText(): string {
    if (this.loadState === 'ready') return 'SSH 已就绪';
    if (this.loadState === 'disabled') return 'SSH 未启用';
    if (this.loadState === 'loading') return '检测中...';
    return '连接失败';
  }

  private cBg(): string { return this.isDarkMode ? '#0E1420' : '#F5F7FB'; }
  private cPaper(): string { return this.isDarkMode ? '#181F2E' : '#FFFFFF'; }
  private cSoft(): string { return this.isDarkMode ? '#222C3E' : '#F1F4F9'; }
  private cText(): string { return this.isDarkMode ? '#F0F4FF' : '#182238'; }
  private cSub(): string { return this.isDarkMode ? '#B1BDD1' : '#5D6C82'; }
  private cMute(): string { return this.isDarkMode ? '#96A7BF' : '#718096'; }
  private cLine(): string { return this.isDarkMode ? '#2C374B' : '#E5EAF1'; }
  private cBlue(): string { return this.isDarkMode ? '#94B7FF' : '#315FDF'; }
  private cTint(): string { return this.isDarkMode ? '#20365A' : '#EDF3FF'; }
  private cLive(): string { return this.isDarkMode ? '#63DFB6' : '#087F60'; }
  private cMint(): string { return this.isDarkMode ? '#13392F' : '#E2F6ED'; }
  private cWarn(): string { return this.isDarkMode ? '#FFC97E' : '#AB600C'; }
  private cSand(): string { return this.isDarkMode ? '#46331F' : '#FFF3DF'; }
  private cRed(): string { return this.isDarkMode ? '#FF949A' : '#C7424B'; }
  private cRose(): string { return this.isDarkMode ? '#47212C' : '#FFF0EF'; }

  private getStatusBadgeColor(): string {
    if (this.loadState === 'ready') return this.cLive();
    if (this.loadState === 'disabled') return this.cWarn();
    if (this.loadState === 'loading') return this.cBlue();
    return this.cRed();
  }

  private getStatusBadgeBg(): string {
    if (this.loadState === 'ready') return this.cMint();
    if (this.loadState === 'disabled') return this.cSand();
    if (this.loadState === 'loading') return this.cTint();
    return this.cRose();
  }

  build() {
    NavDestination() {
      Column() {
        this.NavBar()

        Scroll() {
          Column({ space: 14 }) {
            this.SshStatusCard()
            this.SshCommandCard()
            Blank().height(32)
          }
          .width('100%')
          .padding({ left: 16, right: 16, top: 14 })
        }
        .layoutWeight(1)
        .scrollBar(BarState.Off)
        .edgeEffect(EdgeEffect.Spring)
      }
      .width('100%')
      .height('100%')
      .backgroundColor(this.cBg())
    }
    .hideTitleBar(true)
  }

  @Builder
  NavBar() {
    Row() {
      Button({ type: ButtonType.Normal }) {
        Image($r('app.media.ic_back'))
          .width(20)
          .height(20)
          .fillColor(this.cText())
      }
      .width(38)
      .height(38)
      .borderRadius(10)
      .backgroundColor(this.cSoft())
      .onClick(() => AppNav.pop())

      Column({ space: 2 }) {
        Text('远程终端 / SSH')
          .fontSize(19)
          .fontWeight(FontWeight.Bold)
          .fontColor(this.cText())
        Text(this.computerName)
          .fontSize(12)
          .fontColor(this.cSub())
          .maxLines(1)
          .textOverflow({ overflow: TextOverflow.Ellipsis })
      }
      .alignItems(HorizontalAlign.Start)
      .margin({ left: 10 })
      .layoutWeight(1)

      Button({ type: ButtonType.Normal }) {
        if (this.isBusy) {
          LoadingProgress()
            .width(18)
            .height(18)
            .color(this.cBlue())
        } else {
          Image($r('app.media.ic_refresh'))
            .width(18)
            .height(18)
            .fillColor(this.cText())
        }
      }
      .width(38)
      .height(38)
      .borderRadius(10)
      .backgroundColor(this.cSoft())
      .enabled(!this.isBusy)
      .onClick(() => {
        this.querySshStatus();
      })
    }
    .width('100%')
    .backgroundColor(this.cPaper())
    .border({ width: { bottom: 1 }, color: this.cLine() })
    .padding({ left: 16, right: 16, top: this.topSafeHeight + 2, bottom: 12 })
  }

  @Builder
  SshStatusCard() {
    Column({ space: 12 }) {
      Row() {
        Row({ space: 8 }) {
          Image($r('app.media.ic_keyboard'))
            .width(18)
            .height(18)
            .fillColor(this.getStatusBadgeColor())
          Text('主机 SSH 状态')
            .fontSize(15)
            .fontWeight(FontWeight.Bold)
            .fontColor(this.cText())
        }

        Blank()

        Row({ space: 6 }) {
          Circle({ width: 7, height: 7 })
            .fill(this.getStatusBadgeColor())
          Text(this.getStatusBadgeText())
            .fontSize(12)
            .fontWeight(FontWeight.Medium)
            .fontColor(this.getStatusBadgeColor())
        }
        .padding({ left: 9, right: 9, top: 4, bottom: 4 })
        .backgroundColor(this.getStatusBadgeBg())
        .borderRadius(7)
      }
      .width('100%')

      Text(this.statusMessage)
        .fontSize(13.5)
        .fontColor(this.cSub())
        .width('100%')

      Column({ space: 8 }) {
        this.InfoRow('服务状态', this.sshEnabled ? '已启用 (enabled)' : '未启用')
        this.InfoRow('主机地址', this.sshAddress || this.host || '--')
        this.InfoRow('SSH 端口', this.sshPort.toString())
        this.InfoRow('登录用户', this.sshUsername || '--')
        if (this.sshPlatform.length > 0) {
          this.InfoRow('主机平台', this.sshPlatform)
        }
      }
      .width('100%')
      .padding(12)
      .backgroundColor(this.cSoft())
      .borderRadius(12)
      .border({ width: 1, color: this.cLine() })
    }
    .width('100%')
    .padding(16)
    .backgroundColor(this.cPaper())
    .borderRadius(16)
    .border({ width: 1, color: this.cLine() })
  }

  @Builder
  InfoRow(label: string, value: string) {
    Row() {
      Text(label)
        .fontSize(12.5)
        .fontColor(this.cMute())
      Blank()
      Text(value)
        .fontSize(13.5)
        .fontWeight(FontWeight.Medium)
        .fontColor(this.cText())
    }
    .width('100%')
  }

  @Builder
  SshCommandCard() {
    Column({ space: 12 }) {
      Row({ space: 8 }) {
        Image($r('app.media.ic_plug'))
          .width(18)
          .height(18)
          .fillColor(this.cBlue())
        Text('SSH 连接命令')
          .fontSize(15)
          .fontWeight(FontWeight.Bold)
          .fontColor(this.cText())
      }
      .width('100%')

      Row() {
        Text(this.getSshCommand())
          .fontSize(13.5)
          .fontColor(this.cBlue())
          .fontFamily('monospace')
          .copyOption(CopyOptions.LocalDevice)
          .layoutWeight(1)
      }
      .width('100%')
      .padding(12)
      .backgroundColor(this.cSoft())
      .borderRadius(10)
      .border({ width: 1, color: this.cLine() })

      Row({ space: 10 }) {
        Button({ type: ButtonType.Normal }) {
          Row({ space: 6 }) {
            Image($r('app.media.ic_copy'))
              .width(16)
              .height(16)
              .fillColor(this.cText())
            Text('复制命令')
              .fontSize(14)
              .fontWeight(FontWeight.Medium)
              .fontColor(this.cText())
          }
          .justifyContent(FlexAlign.Center)
        }
        .layoutWeight(1)
        .height(42)
        .borderRadius(10)
        .backgroundColor(this.cSoft())
        .border({ width: 1, color: this.cLine() })
        .opacity(this.sshEnabled && !this.isBusy ? 1.0 : 0.43)
        .enabled(this.sshEnabled && !this.isBusy)
        .onClick(() => {
          this.copySshCommand();
        })

        Button({ type: ButtonType.Normal }) {
          Row({ space: 6 }) {
            Image($r('app.media.ic_play'))
              .width(16)
              .height(16)
              .fillColor('#FFFFFF')
            Text('快速连接')
              .fontSize(14)
              .fontWeight(FontWeight.Medium)
              .fontColor('#FFFFFF')
          }
          .justifyContent(FlexAlign.Center)
        }
        .layoutWeight(1)
        .height(42)
        .borderRadius(10)
        .backgroundColor('#3261E7')
        .opacity(this.sshEnabled && !this.isBusy ? 1.0 : 0.43)
        .enabled(this.sshEnabled && !this.isBusy)
        .onClick(() => {
          this.quickConnectSsh();
        })
      }
      .width('100%')

      Button({ type: ButtonType.Normal }) {
        Row({ space: 8 }) {
          if (this.isBusy) {
            LoadingProgress()
              .width(16)
              .height(16)
              .color(this.cSub())
          } else {
            Image($r('app.media.ic_refresh'))
              .width(16)
              .height(16)
              .fillColor(this.cSub())
          }
          Text(this.isBusy ? '正在刷新状态...' : '刷新 SSH 状态')
            .fontSize(13.5)
            .fontColor(this.cSub())
        }
        .justifyContent(FlexAlign.Center)
      }
      .width('100%')
      .height(40)
      .borderRadius(10)
      .backgroundColor(Color.Transparent)
      .border({ width: 1, color: this.cLine() })
      .enabled(!this.isBusy)
      .onClick(() => {
        this.querySshStatus();
      })
    }
    .width('100%')
    .padding(16)
    .backgroundColor(this.cPaper())
    .borderRadius(16)
    .border({ width: 1, color: this.cLine() })
  }
}

@Builder
export function TerminalPageBuilder() {
  TerminalPage()
}
