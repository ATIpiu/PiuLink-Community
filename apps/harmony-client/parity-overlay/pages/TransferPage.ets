/*
 * PiuLink for HarmonyOS
 * 文件传输页面 — 配对状态、文本发送到主机剪贴板、文件选择与传输日志
 */

import { common } from '@kit.AbilityKit';
import { deviceInfo, pasteboard } from '@kit.BasicServicesKit';
import { fileIo, picker } from '@kit.CoreFileKit';
import { AppNav } from '../common/AppNav';
import { Logger } from '../common/Logger';
import { AppColors, AppShadows, AppSizes, AppSpacing } from '../common/Theme';
import {
  DEFAULT_COMPANION_PORT,
  HostCompanionService,
  TransferPairResponse
} from '../service/HostCompanionService';
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { StringUtil } from '../utils/StringUtil';
import { ToastQueue } from '../utils/ToastQueue';

const TAG = 'TransferPage';
const DEFAULT_TRANSFER_PORT = 53318;

export interface TransferPageParams {
  computerUuid: string;
  computerName: string;
  host: string;
  companionPort: number;
  serverCert?: string;
  transferPort?: number;
}

type PairStatusKind = 'checking' | 'paired' | 'denied' | 'error';
type TransferLogKind = 'text' | 'file' | 'pair';
type TransferLogStatus = 'success' | 'pending' | 'error';

interface SelectedFileInfo {
  uri: string;
  name: string;
  size: number;
  sizeText: string;
  status: string;
}

interface TransferLogItem {
  id: string;
  kind: TransferLogKind;
  title: string;
  detail: string;
  status: TransferLogStatus;
  timeText: string;
}

function formatByteSize(bytes: number): string {
  if (bytes < 0) {
    return '0 B';
  }
  if (bytes < 1024) {
    return `${bytes} B`;
  }
  if (bytes < 1024 * 1024) {
    return `${(bytes / 1024).toFixed(1)} KB`;
  }
  if (bytes < 1024 * 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  }
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function extractFileNameFromUri(uri: string): string {
  let decoded = uri;
  try {
    decoded = decodeURIComponent(uri);
  } catch (_e) {
    decoded = uri;
  }
  const slashIdx = decoded.lastIndexOf('/');
  if (slashIdx >= 0 && slashIdx < decoded.length - 1) {
    return decoded.substring(slashIdx + 1);
  }
  return decoded;
}

function formatNowTime(): string {
  const now = new Date();
  const hh = now.getHours().toString().padStart(2, '0');
  const mm = now.getMinutes().toString().padStart(2, '0');
  const ss = now.getSeconds().toString().padStart(2, '0');
  return `${hh}:${mm}:${ss}`;
}

@Component
struct TransferPage {
  @StorageProp('topSafeHeight') topSafeHeight: number = 56;

  @State computerUuid: string = '';
  @State computerName: string = '目标主机';
  @State host: string = '';
  @State companionPort: number = DEFAULT_COMPANION_PORT;
  @State transferPort: number = DEFAULT_TRANSFER_PORT;
  private serverCert?: string = undefined;

  @State pairStatus: PairStatusKind = 'checking';
  @State pairDetail: string = '正在检查主机文件传输配对状态...';
  @State isPairingBusy: boolean = false;
  @State savedToken: string = '';

  @State textInput: string = '';
  @State isSendingText: boolean = false;
  @State isPickingFiles: boolean = false;
  @State selectedFiles: SelectedFileInfo[] = [];
  @State transferLogs: TransferLogItem[] = [];

  private clipboardSeq: number = 1;
  private sessionId: string = StringUtil.generateUUID();

  aboutToAppear(): void {
    try {
      const params = AppNav.topParams<TransferPageParams>();
      if (params) {
        this.computerUuid = params.computerUuid || '';
        this.computerName = params.computerName || params.host || '目标主机';
        this.host = params.host || '';
        this.companionPort = params.companionPort > 0 ? params.companionPort : DEFAULT_COMPANION_PORT;
        this.serverCert = params.serverCert;
        this.transferPort = params.transferPort && params.transferPort > 0
          ? params.transferPort
          : DEFAULT_TRANSFER_PORT;
      }
    } catch (err) {
      Logger.warn(TAG, `读取路由参数失败: ${(err as Error).message}`);
    }
    this.initializePairing();
  }

  private tokenPreferenceKey(): string {
    return `piulink.transfer.token.${this.computerUuid || this.host}`;
  }

  private async getOrCreateClientDeviceId(): Promise<string> {
    const key = 'piulink.client.device_id';
    try {
      const existing = await PreferencesUtil.get<string>(key, '');
      if (existing && existing.trim().length > 0) {
        return existing.trim();
      }
      const generated = StringUtil.generateUUID();
      await PreferencesUtil.put(key, generated);
      return generated;
    } catch (_e) {
      return this.sessionId;
    }
  }

  private getDeviceName(): string {
    return deviceInfo.marketName || deviceInfo.productModel || 'HarmonyOS';
  }

  private appendLog(kind: TransferLogKind, title: string, detail: string, status: TransferLogStatus): void {
    const entry: TransferLogItem = {
      id: `${Date.now()}_${Math.random().toString(36).substring(2, 8)}`,
      kind: kind,
      title: title,
      detail: detail,
      status: status,
      timeText: formatNowTime()
    };
    const next: TransferLogItem[] = [entry];
    const limit = Math.min(this.transferLogs.length, 19);
    for (let i = 0; i < limit; i++) {
      next.push(this.transferLogs[i]);
    }
    this.transferLogs = next;
  }

  private async initializePairing(): Promise<void> {
    if (!this.host) {
      this.pairStatus = 'error';
      this.pairDetail = '缺少有效的主机地址';
      return;
    }
    try {
      this.savedToken = await PreferencesUtil.get<string>(this.tokenPreferenceKey(), '');
    } catch (_e) {
      this.savedToken = '';
    }
    await this.checkOrRequestPairing(true);
  }

  private async checkOrRequestPairing(refreshOnly: boolean): Promise<void> {
    if (this.isPairingBusy || !this.host) {
      return;
    }
    this.isPairingBusy = true;
    this.pairStatus = 'checking';
    this.pairDetail = refreshOnly
      ? '正在验证文件传输配对状态...'
      : '正在向主机请求文件传输配对授权，请在主机端确认...';

    try {
      const deviceId = await this.getOrCreateClientDeviceId();
      const result: TransferPairResponse = await HostCompanionService.pairFileTransfer(
        this.host,
        this.companionPort,
        deviceId,
        this.getDeviceName(),
        this.savedToken.length > 0 ? this.savedToken : undefined,
        refreshOnly,
        this.serverCert
      );

      if (!result.error) {
        if (result.token && result.token.length > 0) {
          this.savedToken = result.token;
          try {
            await PreferencesUtil.put(this.tokenPreferenceKey(), result.token);
          } catch (_saveErr) {
            // 忽略本地保存异常
          }
        }
        this.pairStatus = 'paired';
        this.pairDetail = `已建立加密配对 (${result.status || 'ok'})`;
        if (!refreshOnly) {
          ToastQueue.show({ message: '主机已授权文件传输', duration: 1800 });
          this.appendLog('pair', '文件传输配对成功', `${this.host}:${this.companionPort}`, 'success');
        }
      } else if (
        result.error === 'pairing_denied' ||
        result.status === 'pairing_denied' ||
        result.status === 'http_403'
      ) {
        this.pairStatus = 'denied';
        this.pairDetail = '主机尚未授权本设备进行文件传输，请点击下方按钮请求授权';
        if (!refreshOnly) {
          ToastQueue.show({ message: '主机拒绝了文件传输配对请求', duration: 2200 });
          this.appendLog('pair', '配对请求被拒绝', result.error, 'error');
        }
      } else {
        this.pairStatus = 'error';
        this.pairDetail = `配对状态异常: ${result.error}`;
        if (!refreshOnly) {
          ToastQueue.show({ message: `配对失败: ${result.error}`, duration: 2200 });
          this.appendLog('pair', '文件传输配对失败', result.error, 'error');
        }
      }
    } catch (err) {
      const msg = (err as Error).message || '网络异常';
      this.pairStatus = 'error';
      this.pairDetail = `连接主机失败: ${msg}`;
      if (!refreshOnly) {
        ToastQueue.show({ message: `配对失败: ${msg}`, duration: 2200 });
        this.appendLog('pair', '文件传输配对异常', msg, 'error');
      }
    } finally {
      this.isPairingBusy = false;
    }
  }

  private async pasteTextFromClipboard(): Promise<void> {
    try {
      const board = pasteboard.getSystemPasteboard();
      const data = await board.getData();
      const text = data.getPrimaryText();
      if (!text || text.trim().length === 0) {
        ToastQueue.show({ message: '剪贴板中没有文本内容', duration: 1500 });
        return;
      }
      this.textInput = text;
      ToastQueue.show({ message: '已粘贴剪贴板文本', duration: 1200 });
    } catch (_err) {
      ToastQueue.show({ message: '读取剪贴板失败', duration: 1500 });
    }
  }

  private async sendTextToHost(): Promise<void> {
    const content = this.textInput.trim();
    if (!content || this.isSendingText) {
      return;
    }
    if (!this.host) {
      ToastQueue.show({ message: '未找到有效主机地址', duration: 1800 });
      return;
    }
    this.isSendingText = true;
    const preview = content.length > 48 ? `${content.substring(0, 48)}…` : content;
    try {
      const seq = this.clipboardSeq++;
      const res = await HostCompanionService.syncClipboard(
        this.host,
        this.companionPort,
        this.sessionId,
        seq,
        content,
        this.serverCert
      );
      if (res && res.applied !== false) {
        ToastQueue.show({ message: '文本已发送到主机剪贴板', duration: 1800 });
        this.appendLog('text', '发送文本到主机剪贴板', preview, 'success');
        this.textInput = '';
      } else {
        ToastQueue.show({ message: '主机未接受剪贴板同步，请确认已配对并在线', duration: 2200 });
        this.appendLog('text', '发送文本失败', '主机未返回成功确认', 'error');
      }
    } catch (err) {
      const msg = (err as Error).message || '请求失败';
      ToastQueue.show({ message: `发送失败: ${msg}`, duration: 2200 });
      this.appendLog('text', '发送文本失败', msg, 'error');
    } finally {
      this.isSendingText = false;
    }
  }

  private async pickAndSendFiles(): Promise<void> {
    if (this.isPickingFiles) {
      return;
    }
    this.isPickingFiles = true;
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      const docPicker = new picker.DocumentViewPicker(ctx);
      const uris: string[] = await docPicker.select({ maxSelectNumber: 5 });
      if (!uris || uris.length === 0) {
        return;
      }

      const picked: SelectedFileInfo[] = [];
      for (let i = 0; i < uris.length; i++) {
        const uri = uris[i];
        const name = extractFileNameFromUri(uri);
        let size = 0;
        let statusText = this.pairStatus === 'paired'
          ? `已加入队列 (${this.host}:${this.transferPort})`
          : '待配对授权后发送';
        try {
          const opened = fileIo.openSync(uri, fileIo.OpenMode.READ_ONLY);
          try {
            const stat = fileIo.statSync(opened.fd);
            size = stat.size;
          } finally {
            fileIo.closeSync(opened);
          }
        } catch (readErr) {
          Logger.warn(TAG, `读取文件元数据失败: ${(readErr as Error).message}`);
          statusText = '文件元数据读取受限';
        }

        const item: SelectedFileInfo = {
          uri: uri,
          name: name,
          size: size,
          sizeText: formatByteSize(size),
          status: statusText
        };
        picked.push(item);

        this.appendLog(
          'file',
          name,
          `${item.sizeText} · ${statusText}`,
          this.pairStatus === 'paired' ? 'success' : 'pending'
        );
      }

      this.selectedFiles = picked;
      if (this.pairStatus !== 'paired') {
        ToastQueue.show({ message: `已选择 ${picked.length} 个文件，请先完成主机配对授权`, duration: 2200 });
      } else {
        ToastQueue.show({ message: `已选择 ${picked.length} 个文件并记录传输任务`, duration: 1800 });
      }
    } catch (err) {
      const msg = (err as Error).message || '文件选择取消或失败';
      Logger.warn(TAG, `DocumentViewPicker 异常: ${msg}`);
      ToastQueue.show({ message: `选择文件失败: ${msg}`, duration: 2000 });
    } finally {
      this.isPickingFiles = false;
    }
  }

  private getPairBadgeText(): string {
    if (this.pairStatus === 'paired') return '已配对就绪';
    if (this.pairStatus === 'denied') return '待主机授权';
    if (this.pairStatus === 'checking') return '检测中...';
    return '未就绪';
  }

  private getPairBadgeColor(): Resource {
    if (this.pairStatus === 'paired') return AppColors.Success;
    if (this.pairStatus === 'denied') return AppColors.Warning;
    if (this.pairStatus === 'checking') return AppColors.Info;
    return AppColors.Error;
  }

  build() {
    NavDestination() {
      Column() {
        this.NavBar()

        Scroll() {
          Column({ space: AppSpacing.Large }) {
            this.PairingStatusCard()
            this.SendTextCard()
            this.SendFileCard()
            this.TransferLogCard()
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
        Text('文件传输')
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
        if (this.isPairingBusy) {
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
      .enabled(!this.isPairingBusy)
      .onClick(() => {
        this.checkOrRequestPairing(true);
      })
    }
    .width('100%')
    .height(56)
    .padding({ left: AppSpacing.Large, right: AppSpacing.Large })
    .margin({ top: this.topSafeHeight - 12 })
  }

  @Builder
  PairingStatusCard() {
    Column({ space: 12 }) {
      Row() {
        Row({ space: 8 }) {
          Image($r('app.media.ic_shield'))
            .width(18)
            .height(18)
            .fillColor(this.getPairBadgeColor())
          Text('通道配对状态')
            .fontSize(AppSizes.FontSubtitle)
            .fontWeight(FontWeight.Medium)
            .fontColor(AppColors.TextPrimary)
        }

        Blank()

        Row({ space: 6 }) {
          Circle({ width: 7, height: 7 })
            .fill(this.getPairBadgeColor())
          Text(this.getPairBadgeText())
            .fontSize(12)
            .fontWeight(FontWeight.Medium)
            .fontColor(this.getPairBadgeColor())
        }
        .padding({ left: 10, right: 10, top: 4, bottom: 4 })
        .backgroundColor(AppColors.Background)
        .borderRadius(AppSizes.RadiusFull)
        .border({ width: 1, color: AppColors.CardBorder })
      }
      .width('100%')

      Text(`${this.host}:${this.companionPort}  ·  传输端口 ${this.transferPort}`)
        .fontSize(AppSizes.FontCaption)
        .fontColor(AppColors.TextTertiary)
        .width('100%')

      Text(this.pairDetail)
        .fontSize(AppSizes.FontBody)
        .fontColor(AppColors.TextSecondary)
        .width('100%')

      if (this.pairStatus === 'denied' || this.pairStatus === 'error') {
        Button({ type: ButtonType.Normal }) {
          Row({ space: 8 }) {
            if (this.isPairingBusy) {
              LoadingProgress()
                .width(16)
                .height(16)
                .color(AppColors.TextOnPrimary)
            } else {
              Image($r('app.media.ic_key'))
                .width(16)
                .height(16)
                .fillColor(AppColors.TextOnPrimary)
            }
            Text('请求主机配对授权')
              .fontSize(AppSizes.FontBody)
              .fontWeight(FontWeight.Medium)
              .fontColor(AppColors.TextOnPrimary)
          }
          .justifyContent(FlexAlign.Center)
        }
        .width('100%')
        .height(44)
        .borderRadius(AppSizes.RadiusLarge)
        .backgroundColor(AppColors.Primary)
        .enabled(!this.isPairingBusy)
        .onClick(() => {
          this.checkOrRequestPairing(false);
        })
      }
    }
    .width('100%')
    .padding(AppSpacing.Large)
    .backgroundColor(AppColors.CardBackground)
    .borderRadius(AppSizes.RadiusXLarge)
    .border({ width: 1, color: AppColors.CardBorder })
    .shadow(AppShadows.Small)
  }

  @Builder
  SendTextCard() {
    Column({ space: 12 }) {
      Row() {
        Row({ space: 8 }) {
          Image($r('app.media.ic_note_pencil'))
            .width(18)
            .height(18)
            .fillColor(AppColors.Primary)
          Text('发送文本')
            .fontSize(AppSizes.FontSubtitle)
            .fontWeight(FontWeight.Medium)
            .fontColor(AppColors.TextPrimary)
        }

        Blank()

        Button('粘贴剪贴板')
          .height(28)
          .fontSize(12)
          .fontColor(AppColors.Primary)
          .backgroundColor(AppColors.Background)
          .borderRadius(AppSizes.RadiusFull)
          .border({ width: 1, color: AppColors.CardBorder })
          .padding({ left: 10, right: 10 })
          .onClick(() => {
            this.pasteTextFromClipboard();
          })
      }
      .width('100%')

      TextArea({ placeholder: '输入要发送到主机剪贴板的文本或链接...', text: this.textInput })
        .width('100%')
        .height(96)
        .fontSize(AppSizes.FontBody)
        .fontColor(AppColors.TextPrimary)
        .placeholderColor(AppColors.TextTertiary)
        .backgroundColor(AppColors.Background)
        .borderRadius(AppSizes.RadiusLarge)
        .border({ width: 1, color: AppColors.CardBorder })
        .padding(AppSpacing.Medium)
        .onChange((value: string) => {
          this.textInput = value;
        })

      Button({ type: ButtonType.Normal }) {
        Row({ space: 8 }) {
          if (this.isSendingText) {
            LoadingProgress()
              .width(16)
              .height(16)
              .color(AppColors.TextOnPrimary)
          }
          Text(this.isSendingText ? '发送中...' : '发送到主机剪贴板/文件')
            .fontSize(AppSizes.FontBody)
            .fontWeight(FontWeight.Medium)
            .fontColor(AppColors.TextOnPrimary)
        }
        .justifyContent(FlexAlign.Center)
      }
      .width('100%')
      .height(44)
      .borderRadius(AppSizes.RadiusLarge)
      .backgroundColor(AppColors.Primary)
      .opacity(this.textInput.trim().length > 0 && !this.isSendingText ? 1.0 : 0.45)
      .enabled(this.textInput.trim().length > 0 && !this.isSendingText)
      .onClick(() => {
        this.sendTextToHost();
      })
    }
    .width('100%')
    .padding(AppSpacing.Large)
    .backgroundColor(AppColors.CardBackground)
    .borderRadius(AppSizes.RadiusXLarge)
    .border({ width: 1, color: AppColors.CardBorder })
    .shadow(AppShadows.Small)
  }

  @Builder
  SendFileCard() {
    Column({ space: 12 }) {
      Row({ space: 8 }) {
        Image($r('app.media.ic_save_rounded'))
          .width(18)
          .height(18)
          .fillColor(AppColors.Primary)
        Text('发送文件')
          .fontSize(AppSizes.FontSubtitle)
          .fontWeight(FontWeight.Medium)
          .fontColor(AppColors.TextPrimary)
      }
      .width('100%')

      Text('通过系统文件选择器挑选文档、图片或压缩包发送至目标主机')
        .fontSize(AppSizes.FontCaption)
        .fontColor(AppColors.TextSecondary)
        .width('100%')

      Button({ type: ButtonType.Normal }) {
        Row({ space: 8 }) {
          if (this.isPickingFiles) {
            LoadingProgress()
              .width(16)
              .height(16)
              .color(AppColors.Primary)
          } else {
            Image($r('app.media.ic_add'))
              .width(18)
              .height(18)
              .fillColor(AppColors.Primary)
          }
          Text(this.isPickingFiles ? '正在读取文件...' : '选择并发送文件')
            .fontSize(AppSizes.FontBody)
            .fontWeight(FontWeight.Medium)
            .fontColor(AppColors.Primary)
        }
        .justifyContent(FlexAlign.Center)
      }
      .width('100%')
      .height(44)
      .borderRadius(AppSizes.RadiusLarge)
      .backgroundColor(AppColors.Background)
      .border({ width: 1.5, color: AppColors.Primary })
      .enabled(!this.isPickingFiles)
      .onClick(() => {
        this.pickAndSendFiles();
      })

      if (this.selectedFiles.length > 0) {
        Column({ space: 8 }) {
          ForEach(this.selectedFiles, (file: SelectedFileInfo) => {
            Row({ space: 10 }) {
              Column({ space: 2 }) {
                Text(file.name)
                  .fontSize(AppSizes.FontBody)
                  .fontWeight(FontWeight.Medium)
                  .fontColor(AppColors.TextPrimary)
                  .maxLines(1)
                  .textOverflow({ overflow: TextOverflow.Ellipsis })
                Text(`${file.sizeText} · ${file.status}`)
                  .fontSize(11)
                  .fontColor(AppColors.TextSecondary)
                  .maxLines(1)
                  .textOverflow({ overflow: TextOverflow.Ellipsis })
              }
              .alignItems(HorizontalAlign.Start)
              .layoutWeight(1)
            }
            .width('100%')
            .padding(AppSpacing.Medium)
            .backgroundColor(AppColors.Background)
            .borderRadius(AppSizes.RadiusMedium)
            .border({ width: 1, color: AppColors.CardBorder })
          }, (file: SelectedFileInfo) => file.uri)
        }
        .width('100%')
      }
    }
    .width('100%')
    .padding(AppSpacing.Large)
    .backgroundColor(AppColors.CardBackground)
    .borderRadius(AppSizes.RadiusXLarge)
    .border({ width: 1, color: AppColors.CardBorder })
    .shadow(AppShadows.Small)
  }

  @Builder
  TransferLogCard() {
    Column({ space: 10 }) {
      Row() {
        Row({ space: 8 }) {
          Image($r('app.media.ic_list'))
            .width(18)
            .height(18)
            .fillColor(AppColors.TextSecondary)
          Text('最近传输记录')
            .fontSize(AppSizes.FontSubtitle)
            .fontWeight(FontWeight.Medium)
            .fontColor(AppColors.TextPrimary)
        }

        Blank()

        if (this.transferLogs.length > 0) {
          Text('清空')
            .fontSize(AppSizes.FontCaption)
            .fontColor(AppColors.TextTertiary)
            .padding({ left: 8, right: 4, top: 4, bottom: 4 })
            .onClick(() => {
              this.transferLogs = [];
            })
        }
      }
      .width('100%')

      if (this.transferLogs.length === 0) {
        Text('暂无传输记录')
          .fontSize(AppSizes.FontCaption)
          .fontColor(AppColors.TextTertiary)
          .width('100%')
          .textAlign(TextAlign.Center)
          .padding({ top: 12, bottom: 12 })
      } else {
        Column({ space: 8 }) {
          ForEach(this.transferLogs, (item: TransferLogItem) => {
            Row({ space: 10 }) {
              Circle({ width: 8, height: 8 })
                .fill(
                  item.status === 'success'
                    ? AppColors.Success
                    : (item.status === 'pending' ? AppColors.Warning : AppColors.Error)
                )

              Column({ space: 2 }) {
                Row() {
                  Text(item.title)
                    .fontSize(AppSizes.FontBody)
                    .fontColor(AppColors.TextPrimary)
                    .maxLines(1)
                    .textOverflow({ overflow: TextOverflow.Ellipsis })
                    .layoutWeight(1)
                  Text(item.timeText)
                    .fontSize(11)
                    .fontColor(AppColors.TextTertiary)
                    .margin({ left: 8 })
                }
                .width('100%')

                Text(item.detail)
                  .fontSize(12)
                  .fontColor(AppColors.TextSecondary)
                  .maxLines(2)
                  .textOverflow({ overflow: TextOverflow.Ellipsis })
                  .width('100%')
              }
              .alignItems(HorizontalAlign.Start)
              .layoutWeight(1)
            }
            .width('100%')
            .padding(AppSpacing.Medium)
            .backgroundColor(AppColors.Background)
            .borderRadius(AppSizes.RadiusMedium)
            .border({ width: 1, color: AppColors.CardBorder })
          }, (item: TransferLogItem) => item.id)
        }
        .width('100%')
      }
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
export function TransferPageBuilder() {
  TransferPage()
}
