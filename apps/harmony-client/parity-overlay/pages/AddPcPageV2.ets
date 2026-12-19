/*
 * PiuLink for HarmonyOS
 * 添加电脑 / 新连接页面
 */
import { common } from '@kit.AbilityKit';
import { pasteboard } from '@kit.BasicServicesKit';
import { AppNav } from '../common/AppNav';
import { ComputerManager } from '../service/ComputerManager';
import { DeviceAccess } from '../service/DeviceAccess';
import { InviteService } from '../service/InviteService';
import { NvHttp } from '../service/streaming/NvHttp';
import { PairingManager } from '../service/network/PairingManager';
import { QrShareService } from '../service/network/QrShareService';
import { PairState, selectBestAddress } from '../model/ComputerInfo';
import { setPendingAccessPassword, clearPendingAccessPassword } from '../components/AccessPrompt';
import { AppColors, AppSizes, AppSpacing, AppAnimation, AppShadows } from '../common/Theme';
import { DEFAULT_HTTP_PORT, LEGACY_HTTP_PORT, MIN_CUSTOM_PORT, MAX_CUSTOM_PORT } from '../common/NetworkConstants';
import { parseAddressAndPort } from '../utils/NetHelper';
import { ToastQueue } from '../utils/ToastQueue';

export interface AddPcPageParams {
  initialInput?: string;
}

/**
 * 规范化主机输入：将常见中文全角标点替换为 ASCII 标点
 */
function normalizeHostInput(raw: string): string {
  return raw
    .trim()
    .replace(/。/g, '.')
    .replace(/．/g, '.')
    .replace(/：/g, ':')
    .replace(/［/g, '[')
    .replace(/］/g, ']');
}

/**
 * 添加电脑页面
 */
@Component
struct AddPcPageV2 {
  @StorageProp('topSafeHeight') topSafeHeight: number = 56;
  @StorageProp('customHttpPort') customHttpPort: number = 0;
  @State ipAddress: string = '';
  @State connectionPassword: string = '';
  @State isAdding: boolean = false;
  @State statusMessage: string = '';
  @State errorMessage: string = '';

  @State isValidInput: boolean = false;
  @State isInviteInput: boolean = false;
  @State forceP2pDirect: boolean = false;
  @State showSuccess: boolean = false;
  @State inputFocused: boolean = false;
  @State passwordFocused: boolean = false;
  @State canScanQr: boolean = true;

  private computerManager: ComputerManager = ComputerManager.getInstance();

  aboutToAppear(): void {
    this.canScanQr = QrShareService.isScanQrCodeSupported();
    try {
      const params = AppNav.topParams<AddPcPageParams>();
      if (params && params.initialInput && params.initialInput.trim().length > 0) {
        this.applyInputText(params.initialInput);
      }
    } catch (_e) {
      // 无路由参数时忽略
    }
  }

  aboutToDisappear(): void {
    clearPendingAccessPassword();
  }

  private applyInputText(raw: string): void {
    const normalized = normalizeHostInput(raw);
    this.ipAddress = normalized;
    this.errorMessage = '';
    this.validateInput();
  }

  build() {
    NavDestination() {
      Column() {
        this.NavBar()

        Scroll() {
          Column() {
            this.HeaderSection()
            this.QuickActionRow()
            this.InputCard()
            this.HelpSection()
            Blank().height(40)
          }
          .width('100%')
          .constraintSize({ minHeight: '100%' })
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

      Text('新连接')
        .fontSize(AppSizes.FontTitle)
        .fontWeight(FontWeight.Bold)
        .fontColor(AppColors.TextPrimary)
        .margin({ left: AppSpacing.Medium })

      Blank()
    }
    .width('100%')
    .height(56)
    .padding({ left: AppSpacing.Large, right: AppSpacing.Large })
    .margin({ top: this.topSafeHeight - 12 })
  }

  @Builder
  HeaderSection() {
    Column({ space: 6 }) {
      Text('添加电脑或导入邀请')
        .fontSize(AppSizes.FontHeadline)
        .fontWeight(FontWeight.Bold)
        .fontColor(AppColors.TextPrimary)
        .width('100%')

      Text('支持 PiuLink 邀请链接、远程演示链接、IPv4/IPv6 地址、端口或主机名')
        .fontSize(AppSizes.FontCaption)
        .fontColor(AppColors.TextSecondary)
        .width('100%')
    }
    .width('100%')
    .padding({
      left: AppSpacing.Large,
      right: AppSpacing.Large,
      top: AppSpacing.Small,
      bottom: AppSpacing.Medium
    })
  }

  @Builder
  QuickActionRow() {
    Row({ space: 10 }) {
      // 扫码按钮
      Button({ type: ButtonType.Normal }) {
        Row({ space: 6 }) {
          Image($r('app.media.ic_scan'))
            .width(18)
            .height(18)
            .fillColor(AppColors.Primary)
          Text('扫码连接')
            .fontSize(AppSizes.FontBody)
            .fontWeight(FontWeight.Medium)
            .fontColor(AppColors.TextPrimary)
        }
        .justifyContent(FlexAlign.Center)
      }
      .layoutWeight(1)
      .height(44)
      .borderRadius(AppSizes.RadiusLarge)
      .backgroundColor(AppColors.CardBackground)
      .border({ width: 1, color: AppColors.CardBorder })
      .onClick(() => {
        this.scanQrInput();
      })

      // 从剪贴板粘贴按钮
      Button({ type: ButtonType.Normal }) {
        Row({ space: 6 }) {
          Image($r('app.media.ic_copy'))
            .width(18)
            .height(18)
            .fillColor(AppColors.Primary)
          Text('粘贴剪贴板')
            .fontSize(AppSizes.FontBody)
            .fontWeight(FontWeight.Medium)
            .fontColor(AppColors.TextPrimary)
        }
        .justifyContent(FlexAlign.Center)
      }
      .layoutWeight(1)
      .height(44)
      .borderRadius(AppSizes.RadiusLarge)
      .backgroundColor(AppColors.CardBackground)
      .border({ width: 1, color: AppColors.CardBorder })
      .onClick(() => {
        this.pasteFromClipboard();
      })
    }
    .width('100%')
    .padding({ left: AppSpacing.Large, right: AppSpacing.Large, bottom: AppSpacing.Medium })
  }

  @Builder
  InputCard() {
    Column({ space: 14 }) {
      // 主机地址 / 邀请链接输入框
      Column() {
        Row() {
          Text('主机地址或邀请链接')
            .fontSize(AppSizes.FontCaption)
            .fontWeight(FontWeight.Medium)
            .fontColor(this.inputFocused ? AppColors.Primary : AppColors.TextSecondary)
        }
        .width('100%')
        .margin({ bottom: AppSpacing.Small })

        Row() {
          Image($r('app.media.ic_computer'))
            .width(18)
            .height(18)
            .fillColor(this.inputFocused || this.ipAddress ? AppColors.Primary : AppColors.TextTertiary)
            .margin({ right: AppSpacing.Medium })

          TextInput({ placeholder: '邀请链接、IP、IP:端口 或主机名', text: this.ipAddress })
            .layoutWeight(1)
            .height(44)
            .fontSize(AppSizes.FontBody)
            .fontColor(AppColors.TextPrimary)
            .caretColor(AppColors.Primary)
            .placeholderColor(AppColors.TextTertiary)
            .placeholderFont({ size: AppSizes.FontBody })
            .backgroundColor(Color.Transparent)
            .onFocus(() => {
              this.inputFocused = true;
            })
            .onBlur(() => {
              this.inputFocused = false;
            })
            .onChange((value: string) => {
              const normalized = value
                .replace(/。/g, '.')
                .replace(/．/g, '.')
                .replace(/：/g, ':')
                .replace(/［/g, '[')
                .replace(/］/g, ']');
              this.ipAddress = normalized;
              this.errorMessage = '';
              this.validateInput();
            })
            .onSubmit(() => {
              if (this.isValidInput && !this.isAdding) {
                this.addComputer();
              }
            })

          if (this.ipAddress.length > 0) {
            Button({ type: ButtonType.Circle }) {
              Text('✕')
                .fontSize(12)
                .fontColor(AppColors.TextTertiary)
            }
            .width(24)
            .height(24)
            .backgroundColor(AppColors.Background)
            .onClick(() => {
              this.ipAddress = '';
              this.isValidInput = false;
              this.isInviteInput = false;
              this.errorMessage = '';
            })
          }
        }
        .width('100%')
        .height(50)
        .padding({ left: AppSpacing.Medium, right: AppSpacing.Small })
        .backgroundColor(AppColors.Background)
        .borderRadius(AppSizes.RadiusLarge)
        .border({
          width: this.inputFocused ? 1.5 : 1,
          color: this.errorMessage ? AppColors.Error :
            (this.inputFocused ? AppColors.Primary : AppColors.CardBorder)
        })

        if (!this.errorMessage && this.ipAddress.length === 0) {
          Text(this.getEffectivePort() !== DEFAULT_HTTP_PORT
            ? `默认端口 :${this.getEffectivePort()}，支持附加 :端口 与 [IPv6]:端口`
            : `支持 IPv4、IPv6（如 [::1]:${DEFAULT_HTTP_PORT}）与 PiuLink 邀请链接`)
            .fontSize(11)
            .fontColor(AppColors.TextTertiary)
            .margin({ top: AppSpacing.XSmall })
            .alignSelf(ItemAlign.Start)
        }
      }
      .width('100%')

      // 连接密码（可选）输入框
      Column() {
        Row() {
          Text('连接密码（可选）')
            .fontSize(AppSizes.FontCaption)
            .fontWeight(FontWeight.Medium)
            .fontColor(this.passwordFocused ? AppColors.Primary : AppColors.TextSecondary)
        }
        .width('100%')
        .margin({ bottom: AppSpacing.Small })

        Row() {
          Image($r('app.media.ic_key'))
            .width(18)
            .height(18)
            .fillColor(this.passwordFocused || this.connectionPassword ? AppColors.Primary : AppColors.TextTertiary)
            .margin({ right: AppSpacing.Medium })

          TextInput({ placeholder: '连接密码（可选，免主机弹窗审批）', text: this.connectionPassword })
            .type(InputType.Password)
            .maxLength(128)
            .layoutWeight(1)
            .height(44)
            .fontSize(AppSizes.FontBody)
            .fontColor(AppColors.TextPrimary)
            .caretColor(AppColors.Primary)
            .placeholderColor(AppColors.TextTertiary)
            .placeholderFont({ size: AppSizes.FontBody })
            .backgroundColor(Color.Transparent)
            .onFocus(() => {
              this.passwordFocused = true;
            })
            .onBlur(() => {
              this.passwordFocused = false;
            })
            .onChange((value: string) => {
              this.connectionPassword = value;
              this.errorMessage = '';
            })
            .onSubmit(() => {
              if (this.isValidInput && !this.isAdding) {
                this.addComputer();
              }
            })
        }
        .width('100%')
        .height(50)
        .padding({ left: AppSpacing.Medium, right: AppSpacing.Small })
        .backgroundColor(AppColors.Background)
        .borderRadius(AppSizes.RadiusLarge)
        .border({
          width: this.passwordFocused ? 1.5 : 1,
          color: this.passwordFocused ? AppColors.Primary : AppColors.CardBorder
        })

        Text('填写主机设置的连接密码可一键完成配对授权，无需在电脑端手动弹窗确认')
          .fontSize(11)
          .fontColor(AppColors.TextTertiary)
          .margin({ top: AppSpacing.XSmall })
          .alignSelf(ItemAlign.Start)
      }
      .width('100%')

      // PiuLink 邀请链接：强制 P2P 打洞直连开关
      if (this.isInviteInput) {
        Row({ space: 12 }) {
          Column({ space: 2 }) {
            Text('强制 P2P 打洞直连')
              .fontSize(AppSizes.FontBody)
              .fontWeight(FontWeight.Medium)
              .fontColor(AppColors.TextPrimary)
            Text('跳过局域网地址探测，直接通过 P2P 隧道连接主机')
              .fontSize(11)
              .fontColor(AppColors.TextTertiary)
          }
          .alignItems(HorizontalAlign.Start)
          .layoutWeight(1)

          Toggle({ type: ToggleType.Switch, isOn: this.forceP2pDirect })
            .selectedColor(AppColors.Primary)
            .onChange((isOn: boolean) => {
              this.forceP2pDirect = isOn;
            })
        }
        .width('100%')
        .padding({ left: AppSpacing.Medium, right: AppSpacing.Medium, top: 10, bottom: 10 })
        .backgroundColor(AppColors.Background)
        .borderRadius(AppSizes.RadiusLarge)
        .border({ width: 1, color: AppColors.CardBorder })
      }

      // 错误提示
      if (this.errorMessage) {
        Row() {
          Image($r('app.media.ic_error'))
            .width(14)
            .height(14)
            .fillColor(AppColors.Error)
            .margin({ right: 6 })

          Text(this.errorMessage)
            .fontSize(AppSizes.FontCaption)
            .fontColor(AppColors.Error)
            .layoutWeight(1)
        }
        .width('100%')
        .padding(AppSpacing.Medium)
        .backgroundColor('#1AFF5252')
        .borderRadius(AppSizes.RadiusMedium)
      }

      // 主操作按钮
      Button({ type: ButtonType.Normal }) {
        Row() {
          if (this.isAdding) {
            LoadingProgress()
              .width(18)
              .height(18)
              .color(AppColors.TextOnPrimary)
              .margin({ right: AppSpacing.Small })
          } else if (this.showSuccess) {
            Text('✓')
              .fontSize(18)
              .fontColor(AppColors.TextOnPrimary)
              .margin({ right: AppSpacing.Small })
          }
          Text(this.showSuccess
            ? '已添加'
            : (this.isAdding
              ? (this.statusMessage || '连接中...')
              : (this.connectionPassword.trim().length > 0 ? '添加并授权连接' : '添加主机')))
            .fontSize(AppSizes.FontSubtitle)
            .fontWeight(FontWeight.Medium)
            .fontColor(AppColors.TextOnPrimary)
        }
        .justifyContent(FlexAlign.Center)
      }
      .width('100%')
      .height(50)
      .borderRadius(AppSizes.RadiusXLarge)
      .backgroundColor(this.showSuccess ? AppColors.Success : AppColors.Primary)
      .opacity(this.isValidInput && !this.isAdding || this.showSuccess ? 1.0 : 0.4)
      .shadow(this.isValidInput && !this.isAdding ? AppShadows.Medium : AppShadows.Small)
      .onClick(() => {
        if (this.isValidInput && !this.isAdding) {
          this.addComputer();
        }
      })
      .animation({ duration: AppAnimation.Normal })
    }
    .width('100%')
    .padding(AppSpacing.XLarge)
    .margin({ left: AppSpacing.Large, right: AppSpacing.Large })
    .backgroundColor(AppColors.CardBackground)
    .borderRadius(AppSizes.RadiusXLarge)
    .borderWidth(1)
    .borderColor(AppColors.CardBorder)
    .shadow(AppShadows.Small)
  }

  @Builder
  HelpSection() {
    Column() {
      Row() {
        Image($r('app.media.ic_lightbulb'))
          .width(14)
          .height(14)
          .fillColor(AppColors.TextSecondary)
          .margin({ right: 6 })
        Text('支持的连接格式')
          .fontSize(AppSizes.FontCaption)
          .fontWeight(FontWeight.Medium)
          .fontColor(AppColors.TextSecondary)
      }
      .width('100%')
      .margin({ bottom: AppSpacing.Medium })

      Flex({ wrap: FlexWrap.Wrap }) {
        this.TipChip($r('app.media.ic_globe'), 'PiuLink 邀请')
        this.TipChip($r('app.media.ic_broadcast'), '局域网 IP')
        this.TipChip($r('app.media.ic_plug'), 'IP:自定义端口')
        this.TipChip($r('app.media.ic_note_pencil'), `[IPv6]:${this.getEffectivePort()}`)
        this.TipChip($r('app.media.ic_key'), '密码免审批直连')
        this.TipChip($r('app.media.ic_display'), '远程演示链接')
      }
      .width('100%')
    }
    .width('100%')
    .padding({ left: AppSpacing.XLarge, right: AppSpacing.XLarge, top: AppSpacing.XLarge })
  }

  @Builder
  TipChip(icon: Resource, label: string) {
    Row() {
      Image(icon)
        .width(13)
        .height(13)
        .fillColor(AppColors.TextSecondary)
        .margin({ right: 6 })
      Text(label)
        .fontSize(11)
        .fontColor(AppColors.TextSecondary)
    }
    .height(32)
    .padding({ left: AppSpacing.Medium, right: AppSpacing.Medium })
    .backgroundColor(AppColors.CardBackground)
    .borderRadius(AppSizes.RadiusFull)
    .borderWidth(1)
    .borderColor(AppColors.CardBorder)
    .margin({ right: AppSpacing.Small, bottom: AppSpacing.Small })
  }

  private getEffectivePort(): number {
    return this.customHttpPort >= MIN_CUSTOM_PORT && this.customHttpPort <= MAX_CUSTOM_PORT
      ? this.customHttpPort
      : DEFAULT_HTTP_PORT;
  }

  private async scanQrInput(): Promise<void> {
    if (!QrShareService.isScanQrCodeSupported()) {
      this.canScanQr = false;
      ToastQueue.show({
        message: QrShareService.getScanUnsupportedMessage() + '，可粘贴邀请链接或手动输入 IP',
        duration: 2500
      });
      return;
    }
    const scanned = await QrShareService.scanQrCode();
    if (!scanned) {
      ToastQueue.show({ message: '未获取到二维码内容', duration: 1500 });
      return;
    }
    this.applyInputText(scanned);
    if (this.isValidInput) {
      ToastQueue.show({ message: '已填入扫码结果', duration: 1500 });
    }
  }

  private async pasteFromClipboard(): Promise<void> {
    try {
      const board = pasteboard.getSystemPasteboard();
      const data = await board.getData();
      const text = data.getPrimaryText();
      if (!text || text.trim().length === 0) {
        ToastQueue.show({ message: '剪贴板中没有文本内容', duration: 1500 });
        return;
      }
      this.applyInputText(text);
      ToastQueue.show({ message: '已从剪贴板粘贴', duration: 1200 });
    } catch (_err) {
      ToastQueue.show({ message: '读取剪贴板失败', duration: 1500 });
    }
  }

  private validateInput(): void {
    const value = normalizeHostInput(this.ipAddress);
    const localInvite = DeviceAccess.parseInvite(value);
    const parsedInvite = InviteService.parseInvite(value);
    const isPresentation = DeviceAccess.isPresentationLink(value);

    this.isInviteInput = Boolean(localInvite || (parsedInvite && !parsedInvite.isPresentation && !isPresentation));

    if (localInvite || parsedInvite || isPresentation) {
      this.isValidInput = true;
      this.errorMessage = '';
      return;
    }
    if (value.includes('://') || /[/?#@]/.test(value)) {
      this.isValidInput = false;
      this.errorMessage = '请输入有效的 PiuLink 邀请链接、远程演示链接、IP 地址或主机名。';
      return;
    }
    if (!value) {
      this.isValidInput = false;
      return;
    }

    const parseResult = parseAddressAndPort(value);
    if (!parseResult.host) {
      this.isValidInput = false;
      return;
    }

    const address = parseResult.host;
    const port = parseResult.port;

    if (port !== undefined && (port <= 0 || port > 65535)) {
      this.isValidInput = false;
      return;
    }

    // IPv4
    const ipv4Regex = /^(\d{1,3}\.){3}\d{1,3}$/;
    if (ipv4Regex.test(address)) {
      const parts = address.split('.');
      this.isValidInput = parts.every((part: string) => {
        const num = parseInt(part);
        return num >= 0 && num <= 255;
      });
      return;
    }

    // IPv6
    if (address.includes(':')) {
      this.isValidInput = true;
      return;
    }

    // 主机名
    const hostnameRegex = /^[a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?(\.[a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?)*$/;
    this.isValidInput = hostnameRegex.test(address);
  }

  private async addComputer(): Promise<void> {
    if (!this.isValidInput || this.isAdding) {
      return;
    }

    this.isAdding = true;
    this.statusMessage = '正在探测主机...';
    this.errorMessage = '';

    const enteredPassword = this.connectionPassword.trim();
    if (enteredPassword.length > 0) {
      setPendingAccessPassword(enteredPassword);
    } else {
      clearPendingAccessPassword();
    }

    try {
      let address = normalizeHostInput(this.ipAddress);
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;

      if (DeviceAccess.isPresentationLink(address)) {
        try {
          await ctx.startAbility({ action: 'ohos.want.action.viewData', uri: address });
        } catch (_e) {
          throw new Error('找不到可打开远程演示的浏览器。');
        }
        this.isAdding = false;
        this.statusMessage = '';
        return;
      }

      const rawInput = address;
      const localInvite = DeviceAccess.parseInvite(address);
      const parsedInvite = InviteService.parseInvite(address);
      const hints: string[] = localInvite
        ? localInvite.hints
        : (parsedInvite ? parsedInvite.lanHints : []);
      const inviteUuid: string = localInvite
        ? localInvite.uuid
        : (parsedInvite ? parsedInvite.hostUuid.toLowerCase() : '');

      let startedTunnelHandle = -1;
      try {
        if (localInvite || parsedInvite) {
          address = '';
          if (this.forceP2pDirect) {
            this.statusMessage = '正在建立 P2P 打洞直连隧道...';
            const tunnel = InviteService.startP2pTunnel(rawInput);
            if (!tunnel || !tunnel.localAddress) {
              throw new Error('P2P 打洞直连隧道建立失败，请检查网络或确认主机在线。');
            }
            startedTunnelHandle = tunnel.handle;
            address = tunnel.localAddress;
          } else {
            const probePorts: number[] = [this.getEffectivePort()];
            if (!probePorts.includes(DEFAULT_HTTP_PORT)) probePorts.push(DEFAULT_HTTP_PORT);
            if (!probePorts.includes(LEGACY_HTTP_PORT)) probePorts.push(LEGACY_HTTP_PORT);

            const candidateHints: string[] = hints.slice();
            let resolveError = '';
            if (candidateHints.length === 0 && parsedInvite && !parsedInvite.isPresentation) {
              try {
                const resolved = await InviteService.resolveV1(parsedInvite);
                for (const addr of resolved) {
                  candidateHints.push(addr);
                }
              } catch (e) {
                resolveError = (e as Error).message || String(e);
              }
            }

            for (const hint of candidateHints) {
              const endpoint = parseAddressAndPort(hint);
              const base = endpoint.host.includes(':') ? '[' + endpoint.host + ']' : endpoint.host;
              const ports = endpoint.port ? [endpoint.port] : probePorts;
              for (const port of ports) {
                const candidate = `${base}:${port}`;
                try {
                  const info = await new NvHttp(candidate, null, ctx).getServerInfo();
                  if (!inviteUuid || info.uniqueId.toLowerCase() === inviteUuid) {
                    address = candidate;
                    break;
                  }
                } catch (_e) {
                  continue;
                }
              }
              if (address) break;
            }

            if (!address) {
              this.statusMessage = '局域网不可达，正在尝试 P2P 打洞直连...';
              const tunnel = InviteService.startP2pTunnel(rawInput);
              if (tunnel && tunnel.localAddress) {
                startedTunnelHandle = tunnel.handle;
                address = tunnel.localAddress;
              }
            }

            if (!address) {
              const detail = resolveError ? `（邀请解析失败：${resolveError}）` : '';
              throw new Error(`当前网络无法通过局域网或 P2P 直连找到主机${detail}，可改输可达 IP 地址直连。`);
            }
          }
        }

        const result = await this.computerManager.addComputer(address);
        if (localInvite && result) {
          if (result.uuid.toLowerCase() !== localInvite.uuid) {
            throw new Error('目标主机标识已改变。');
          }
          DeviceAccess.rememberInvite(localInvite);
        }

        if (!result) {
          if (startedTunnelHandle > 0) {
            InviteService.stopP2pTunnel(startedTunnelHandle);
            startedTunnelHandle = -1;
          }
          this.errorMessage = '无法连接到主机，请检查地址是否正确';
          this.isAdding = false;
          this.statusMessage = '';
          return;
        }

        if (startedTunnelHandle > 0) {
          this.computerManager.registerP2pTunnel(result.uuid, startedTunnelHandle);
          startedTunnelHandle = -1;
        }
        if ((localInvite || parsedInvite) && result.inviteLink !== rawInput) {
          await this.computerManager.updateComputer(result.uuid, { inviteLink: rawInput });
        }

        // 如果用户输入了连接密码且主机尚未配对，立即完成 DeviceAccess 密码授权
        if (enteredPassword.length > 0 && result.pairState !== PairState.PAIRED) {
          this.statusMessage = '正在使用密码授权...';
          const bestAddr = selectBestAddress(result);
          const info = await NvHttp.fromComputer(result, ctx).getServerInfo();
          const manager = new PairingManager(bestAddr, result.uuid, ctx, result.httpPort);
          await manager.initialize();
          const host = parseAddressAndPort(bestAddr).host;
          const grant = await DeviceAccess.authorize(
            host,
            result.uuid,
            result.serverCert || '',
            ctx,
            info.companionPort
          );
          await this.computerManager.updateComputer(result.uuid, {
            pairState: PairState.PAIRED,
            serverCert: grant.cert
          });
          DeviceAccess.rememberGrant(result.uuid, host, grant);
        }
      } catch (innerErr) {
        if (startedTunnelHandle > 0) {
          InviteService.stopP2pTunnel(startedTunnelHandle);
        }
        throw innerErr instanceof Error ? innerErr : new Error(String(innerErr));
      }

      this.getUIContext().animateTo({ duration: AppAnimation.Normal, curve: Curve.EaseOut }, () => {
        this.showSuccess = true;
        this.isAdding = false;
        this.statusMessage = '';
      });

      ToastQueue.show({
        message: enteredPassword.length > 0 ? '主机已添加并完成授权' : '主机添加成功',
        duration: 1500
      });

      setTimeout(() => {
        AppNav.pop();
      }, 600);
    } catch (err) {
      this.errorMessage = (err as Error).message || '连接失败，请重试';
      this.isAdding = false;
      this.statusMessage = '';
    } finally {
      clearPendingAccessPassword();
    }
  }
}

@Builder
export function AddPcPageV2Builder() {
  AddPcPageV2()
}
