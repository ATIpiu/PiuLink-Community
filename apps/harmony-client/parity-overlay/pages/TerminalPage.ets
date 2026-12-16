/*
 * PiuLink for HarmonyOS
 * 远程终端 / SSH 页面 — 查询主机 Companion /v1/ssh 状态、一键复制 SSH 命令与快捷连接
 */

import { common } from '@kit.AbilityKit';
import { pasteboard } from '@kit.BasicServicesKit';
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
  private disposed: boolean = false;

  aboutToAppear(): void {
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
    if (pinnedCert && filesDir) {
      return {
        connectTimeout: 4000,
        transferTimeout: 8000,
        pinnedCert: pinnedCert,
        skipServerValidation: false,
        clientCertPath: `${filesDir}/client_cert.pem`,
        clientKeyPath: `${filesDir}/client_key.pem`,
        headers: headers
      };
    }
    return {
      connectTimeout: 4000,
      transferTimeout: 8000,
      pinnedCert: pinnedCert,
      skipServerValidation: !pinnedCert,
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

  private getSshCommand(): string {
    const addr = this.sshAddress || this.host || '127.0.0.1';
    const userPart = this.sshUsername.length > 0 ? `${this.sshUsername}@` : '';
    const port = this.sshPort > 0 ? this.sshPort : DEFAULT_SSH_PORT;
    return `ssh ${userPart}${addr} -p ${port}`;
  }

  private getSshUri(): string {
    const addr = formatAddressForUrl(this.sshAddress || this.host || '127.0.0.1');
    const userPart = this.sshUsername.length > 0 ? `${encodeURIComponent(this.sshUsername)}@` : '';
    const port = this.sshPort > 0 ? this.sshPort : DEFAULT_SSH_PORT;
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

  private getStatusBadgeColor(): Resource {
    if (this.loadState === 'ready') return AppColors.Success;
    if (this.loadState === 'disabled') return AppColors.Warning;
    if (this.loadState === 'loading') return AppColors.Info;
    return AppColors.Error;
  }

  build() {
    NavDestination() {
      Column() {
        this.NavBar()

        Scroll() {
          Column({ space: AppSpacing.Large }) {
            this.SshStatusCard()
            this.SshCommandCard()
            Blank().height(32)
          }
          .width('100%')
          .padding({ left: AppSpacing.Large, right: AppSpacing.Large, top: AppSpacing.Small })
        }
        .layoutWeight(1)
        .scrollBar(BarState.Off)
        .edgeEffect(EdgeEffect.Spring)
      }
      .width('100%')
      .height('100%')
      .backgroundColor(AppColors.Background)
    }
    .hideTitleBar(true)
  }

  @Builder
  NavBar() {
    Row() {
      Button({ type: ButtonType.Circle }) {
        Image($r('app.media.ic_back'))
          .width(20)
          .height(20)
          .fillColor(AppColors.TextPrimary)
      }
      .width(36)
      .height(36)
      .backgroundColor(AppColors.CardBackground)
      .border({ width: 1, color: AppColors.CardBorder })
      .onClick(() => AppNav.pop())

      Column({ space: 2 }) {
        Text('远程终端 / SSH')
          .fontSize(AppSizes.FontTitle)
          .fontWeight(FontWeight.Bold)
          .fontColor(AppColors.TextPrimary)
        Text(this.computerName)
          .fontSize(AppSizes.FontCaption)
          .fontColor(AppColors.TextSecondary)
          .maxLines(1)
          .textOverflow({ overflow: TextOverflow.Ellipsis })
      }
      .alignItems(HorizontalAlign.Start)
      .margin({ left: AppSpacing.Medium })
      .layoutWeight(1)

      Button({ type: ButtonType.Circle }) {
        if (this.isBusy) {
          LoadingProgress()
            .width(18)
            .height(18)
            .color(AppColors.Primary)
        } else {
          Image($r('app.media.ic_refresh'))
            .width(18)
            .height(18)
            .fillColor(AppColors.TextPrimary)
        }
      }
      .width(36)
      .height(36)
      .backgroundColor(AppColors.CardBackground)
      .border({ width: 1, color: AppColors.CardBorder })
      .enabled(!this.isBusy)
      .onClick(() => {
        this.querySshStatus();
      })
    }
    .width('100%')
    .height(56)
    .padding({ left: AppSpacing.Large, right: AppSpacing.Large })
    .margin({ top: this.topSafeHeight - 12 })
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
            .fontSize(AppSizes.FontSubtitle)
            .fontWeight(FontWeight.Medium)
            .fontColor(AppColors.TextPrimary)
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
        .padding({ left: 10, right: 10, top: 4, bottom: 4 })
        .backgroundColor(AppColors.Background)
        .borderRadius(AppSizes.RadiusFull)
        .border({ width: 1, color: AppColors.CardBorder })
      }
      .width('100%')

      Text(this.statusMessage)
        .fontSize(AppSizes.FontBody)
        .fontColor(AppColors.TextSecondary)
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
      .padding(AppSpacing.Medium)
      .backgroundColor(AppColors.Background)
      .borderRadius(AppSizes.RadiusLarge)
      .border({ width: 1, color: AppColors.CardBorder })
    }
    .width('100%')
    .padding(AppSpacing.Large)
    .backgroundColor(AppColors.CardBackground)
    .borderRadius(AppSizes.RadiusXLarge)
    .border({ width: 1, color: AppColors.CardBorder })
    .shadow(AppShadows.Small)
  }

  @Builder
  InfoRow(label: string, value: string) {
    Row() {
      Text(label)
        .fontSize(AppSizes.FontCaption)
        .fontColor(AppColors.TextTertiary)
      Blank()
      Text(value)
        .fontSize(AppSizes.FontBody)
        .fontWeight(FontWeight.Medium)
        .fontColor(AppColors.TextPrimary)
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
          .fillColor(AppColors.Primary)
        Text('SSH 连接命令')
          .fontSize(AppSizes.FontSubtitle)
          .fontWeight(FontWeight.Medium)
          .fontColor(AppColors.TextPrimary)
      }
      .width('100%')

      Row() {
        Text(this.getSshCommand())
          .fontSize(AppSizes.FontBody)
          .fontColor(AppColors.Primary)
          .fontFamily('monospace')
          .copyOption(CopyOptions.LocalDevice)
          .layoutWeight(1)
      }
      .width('100%')
      .padding(AppSpacing.Medium)
      .backgroundColor(AppColors.Background)
      .borderRadius(AppSizes.RadiusLarge)
      .border({ width: 1, color: AppColors.CardBorder })

      Row({ space: 10 }) {
        Button({ type: ButtonType.Normal }) {
          Row({ space: 6 }) {
            Image($r('app.media.ic_copy'))
              .width(16)
              .height(16)
              .fillColor(AppColors.TextPrimary)
            Text('复制命令')
              .fontSize(AppSizes.FontBody)
              .fontWeight(FontWeight.Medium)
              .fontColor(AppColors.TextPrimary)
          }
          .justifyContent(FlexAlign.Center)
        }
        .layoutWeight(1)
        .height(44)
        .borderRadius(AppSizes.RadiusLarge)
        .backgroundColor(AppColors.Background)
        .border({ width: 1, color: AppColors.CardBorder })
        .onClick(() => {
          this.copySshCommand();
        })

        Button({ type: ButtonType.Normal }) {
          Row({ space: 6 }) {
            Image($r('app.media.ic_play'))
              .width(16)
              .height(16)
              .fillColor(AppColors.TextOnPrimary)
            Text('快速连接')
              .fontSize(AppSizes.FontBody)
              .fontWeight(FontWeight.Medium)
              .fontColor(AppColors.TextOnPrimary)
          }
          .justifyContent(FlexAlign.Center)
        }
        .layoutWeight(1)
        .height(44)
        .borderRadius(AppSizes.RadiusLarge)
        .backgroundColor(AppColors.Primary)
        .opacity(this.sshEnabled ? 1.0 : 0.55)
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
              .color(AppColors.TextSecondary)
          } else {
            Image($r('app.media.ic_refresh'))
              .width(16)
              .height(16)
              .fillColor(AppColors.TextSecondary)
          }
          Text(this.isBusy ? '正在刷新状态...' : '刷新 SSH 状态')
            .fontSize(AppSizes.FontBody)
            .fontColor(AppColors.TextSecondary)
        }
        .justifyContent(FlexAlign.Center)
      }
      .width('100%')
      .height(42)
      .borderRadius(AppSizes.RadiusLarge)
      .backgroundColor(Color.Transparent)
      .border({ width: 1, color: AppColors.CardBorder })
      .enabled(!this.isBusy)
      .onClick(() => {
        this.querySshStatus();
      })
    }
    .width('100%')
    .padding(AppSpacing.Large)
    .backgroundColor(AppColors.CardBackground)
    .borderRadius(AppSizes.RadiusXLarge)
    .border({ width: 1, color: AppColors.CardBorder })
    .shadow(AppShadows.Small)
  }
}

@Builder
export function TerminalPageBuilder() {
  TerminalPage()
}
