/*
 * PiuLink for HarmonyOS
 * 添加电脑 / 新连接页面
 */
import { common, ConfigurationConstant } from '@kit.AbilityKit';
import { buffer } from '@kit.ArkTS';
import { pasteboard } from '@kit.BasicServicesKit';
import { fileIo } from '@kit.CoreFileKit';
import { AppNav } from '../common/AppNav';
import { ComputerManager } from '../service/ComputerManager';
import { DeviceAccess } from '../service/DeviceAccess';
import { InviteService, P2pTunnelSession } from '../service/InviteService';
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
  @State private isDarkMode: boolean = false;

  private computerManager: ComputerManager = ComputerManager.getInstance();
  private popTimeoutId: number = -1;

  aboutToAppear(): void {
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      this.isDarkMode = ctx?.config?.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
    } catch (_e) {
      this.isDarkMode = false;
    }
    try {
      this.canScanQr = QrShareService.isScanQrCodeSupported();
    } catch (_e) {
      this.canScanQr = false;
    }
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
    if (this.popTimeoutId !== -1) {
      clearTimeout(this.popTimeoutId);
      this.popTimeoutId = -1;
    }
    clearPendingAccessPassword();
  }

  private applyInputText(raw: string): void {
    const normalized = normalizeHostInput(raw);
    this.ipAddress = normalized;
    this.errorMessage = '';
    this.validateInput();
  }

  private cBg(): string { return this.isDarkMode ? '#0E1420' : '#F5F7FB'; }
  private cPaper(): string { return this.isDarkMode ? '#181F2E' : '#FFFFFF'; }
  private cSoft(): string { return this.isDarkMode ? '#222C3E' : '#F1F4F9'; }
  private cText(): string { return this.isDarkMode ? '#F0F4FF' : '#182238'; }
  private cSub(): string { return this.isDarkMode ? '#B1BDD1' : '#5D6C82'; }
  private cMute(): string { return this.isDarkMode ? '#96A7BF' : '#718096'; }
  private cLine(): string { return this.isDarkMode ? '#2C374B' : '#E5EAF1'; }
  private cBlue(): string { return this.isDarkMode ? '#94B7FF' : '#3261E7'; }
  private cRed(): string { return this.isDarkMode ? '#FF949A' : '#C7424B'; }
  private cRose(): string { return this.isDarkMode ? '#47212C' : '#FFF0EF'; }
  private cLive(): string { return this.isDarkMode ? '#63DFB6' : '#087F60'; }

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

      Text('新连接')
        .fontSize(20)
        .fontWeight(FontWeight.Bold)
        .fontColor(this.cText())
        .margin({ left: 10 })

      Blank()
    }
    .width('100%')
    .backgroundColor(this.cPaper())
    .border({ width: { bottom: 1 }, color: this.cLine() })
    .padding({ left: 16, right: 16, top: this.topSafeHeight + 2, bottom: 12 })
  }

  @Builder
  HeaderSection() {
    Column({ space: 6 }) {
      Text('连接到另一台电脑')
        .fontSize(22)
        .fontWeight(FontWeight.Bold)
        .fontColor(this.cText())
        .width('100%')

      Text('在对方电脑的 PiuLink 首页找到「本机远控码」和「临时密码」，填入下方即可连接；也支持邀请链接或 IP。')
        .fontSize(12.5)
        .lineHeight(18)
        .fontColor(this.cSub())
        .width('100%')
    }
    .width('100%')
    .padding({
      left: 19,
      right: 19,
      top: 16,
      bottom: 12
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
            .fillColor(this.cBlue())
          Text('扫码连接')
            .fontSize(14)
            .fontWeight(FontWeight.Medium)
            .fontColor(this.cText())
        }
        .justifyContent(FlexAlign.Center)
      }
      .layoutWeight(1)
      .height(44)
      .borderRadius(12)
      .backgroundColor(this.cPaper())
      .border({ width: 1, color: this.cLine() })
      .onClick(() => {
        this.scanQrInput();
      })

      // 从剪贴板粘贴按钮
      Button({ type: ButtonType.Normal }) {
        Row({ space: 6 }) {
          Image($r('app.media.ic_copy'))
            .width(18)
            .height(18)
            .fillColor(this.cBlue())
          Text('粘贴剪贴板')
            .fontSize(14)
            .fontWeight(FontWeight.Medium)
            .fontColor(this.cText())
        }
        .justifyContent(FlexAlign.Center)
      }
      .layoutWeight(1)
      .height(44)
      .borderRadius(12)
      .backgroundColor(this.cPaper())
      .border({ width: 1, color: this.cLine() })
      .onClick(() => {
        this.pasteFromClipboard();
      })
    }
    .width('100%')
    .padding({ left: 19, right: 19, bottom: 14 })
  }

  @Builder
  InputCard() {
    Column({ space: 14 }) {
      // 主机地址 / 邀请链接输入框
      Column() {
        Row() {
          Text('9 位远程代码、主机地址或邀请链接')
            .fontSize(13)
            .fontWeight(FontWeight.Medium)
            .fontColor(this.inputFocused ? this.cBlue() : this.cSub())
        }
        .width('100%')
        .margin({ bottom: 8 })

        Row() {
          Image($r('app.media.ic_computer'))
            .width(18)
            .height(18)
            .fillColor(this.inputFocused || this.ipAddress ? this.cBlue() : this.cMute())
            .margin({ right: 10 })

          TextInput({ placeholder: '对方的 9 位远控码，如 123 456 789（也可粘贴邀请链接 / IP）', text: this.ipAddress })
            .layoutWeight(1)
            .height(44)
            .fontSize(14)
            .fontColor(this.cText())
            .caretColor(this.cBlue())
            .placeholderColor(this.cMute())
            .placeholderFont({ size: 14 })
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
                .fontColor(this.cMute())
            }
            .width(24)
            .height(24)
            .backgroundColor(this.cPaper())
            .onClick(() => {
              this.ipAddress = '';
              this.isValidInput = false;
              this.isInviteInput = false;
              this.errorMessage = '';
            })
          }
        }
        .width('100%')
        .height(48)
        .padding({ left: 12, right: 8 })
        .backgroundColor(this.cSoft())
        .borderRadius(10)
        .border({
          width: this.inputFocused ? 1.5 : 1,
          color: this.errorMessage ? this.cRed() :
            (this.inputFocused ? this.cBlue() : this.cLine())
        })

        if (!this.errorMessage && this.ipAddress.length === 0) {
          Text(this.getEffectivePort() !== DEFAULT_HTTP_PORT
            ? `默认端口 :${this.getEffectivePort()}，支持附加 :端口 与 [IPv6]:端口`
            : `支持 IPv4、IPv6（如 [::1]:${DEFAULT_HTTP_PORT}）与 PiuLink 邀请链接`)
            .fontSize(11.5)
            .fontColor(this.cMute())
            .margin({ top: 6 })
            .alignSelf(ItemAlign.Start)
        }
      }
      .width('100%')

      // 连接密码（可选）输入框
      Column() {
        Row() {
          Text('连接密码（可选）')
            .fontSize(13)
            .fontWeight(FontWeight.Medium)
            .fontColor(this.passwordFocused ? this.cBlue() : this.cSub())
        }
        .width('100%')
        .margin({ bottom: 8 })

        Row() {
          Image($r('app.media.ic_key'))
            .width(18)
            .height(18)
            .fillColor(this.passwordFocused || this.connectionPassword ? this.cBlue() : this.cMute())
            .margin({ right: 10 })

          TextInput({ placeholder: '对方的临时密码或固定密码（已信任的设备可不填）', text: this.connectionPassword })
            .type(InputType.Password)
            .showPasswordIcon(true)
            .maxLength(128)
            .layoutWeight(1)
            .height(44)
            .fontSize(14)
            .fontColor(this.cText())
            .caretColor(this.cBlue())
            .placeholderColor(this.cMute())
            .placeholderFont({ size: 14 })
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
        .height(48)
        .padding({ left: 12, right: 8 })
        .backgroundColor(this.cSoft())
        .borderRadius(10)
        .border({
          width: this.passwordFocused ? 1.5 : 1,
          color: this.passwordFocused ? this.cBlue() : this.cLine()
        })

        Text('填写主机设置的连接密码可一键完成配对授权，无需在电脑端手动弹窗确认')
          .fontSize(11.5)
          .fontColor(this.cMute())
          .margin({ top: 6 })
          .alignSelf(ItemAlign.Start)
      }
      .width('100%')

      // PiuLink 邀请链接：强制 P2P 打洞直连开关
      if (this.isInviteInput) {
        Row({ space: 12 }) {
          Column({ space: 2 }) {
            Text('强制 P2P 打洞直连')
              .fontSize(14)
              .fontWeight(FontWeight.Medium)
              .fontColor(this.cText())
            Text('跳过局域网地址探测，直接通过 P2P 隧道连接主机')
              .fontSize(11.5)
              .fontColor(this.cMute())
          }
          .alignItems(HorizontalAlign.Start)
          .layoutWeight(1)

          Toggle({ type: ToggleType.Switch, isOn: this.forceP2pDirect })
            .selectedColor('#3261E7')
            .onChange((isOn: boolean) => {
              this.forceP2pDirect = isOn;
            })
        }
        .width('100%')
        .padding({ left: 12, right: 12, top: 10, bottom: 10 })
        .backgroundColor(this.cSoft())
        .borderRadius(12)
        .border({ width: 1, color: this.cLine() })
      }

      // 错误提示
      if (this.errorMessage) {
        Row() {
          Image($r('app.media.ic_error'))
            .width(14)
            .height(14)
            .fillColor(this.cRed())
            .margin({ right: 6 })

          Text(this.errorMessage)
            .fontSize(12.5)
            .fontColor(this.cRed())
            .layoutWeight(1)
        }
        .width('100%')
        .padding(12)
        .backgroundColor(this.cRose())
        .borderRadius(10)
      }

      // 主操作按钮
      Button({ type: ButtonType.Normal }) {
        Row() {
          if (this.isAdding) {
            LoadingProgress()
              .width(18)
              .height(18)
              .color('#FFFFFF')
              .margin({ right: 8 })
          } else if (this.showSuccess) {
            Text('✓')
              .fontSize(18)
              .fontColor('#FFFFFF')
              .margin({ right: 8 })
          }
          Text(this.showSuccess
            ? '已添加'
            : (this.isAdding
              ? (this.statusMessage || '连接中...')
              : (this.connectionPassword.trim().length > 0 ? '添加并授权连接' : '添加主机')))
            .fontSize(15)
            .fontWeight(FontWeight.Medium)
            .fontColor('#FFFFFF')
        }
        .justifyContent(FlexAlign.Center)
      }
      .width('100%')
      .height(46)
      .borderRadius(13)
      .linearGradient(this.showSuccess
        ? { angle: 135, colors: [[this.cLive(), 0.0], [this.cLive(), 1.0]] }
        : { angle: 135, colors: [['#4473F2', 0.0], ['#3261E7', 1.0]] })
      .shadow({
        radius: 10,
        color: this.isDarkMode ? '#4A1B45B5' : '#2B3261E7',
        offsetX: 0,
        offsetY: 3
      })
      .opacity(this.isValidInput && !this.isAdding || this.showSuccess ? 1.0 : 0.43)
      .onClick(() => {
        if (this.isValidInput && !this.isAdding) {
          this.addComputer();
        }
      })
      .animation({ duration: AppAnimation.Normal })
    }
    .width('100%')
    .padding(18)
    .margin({ left: 19, right: 19 })
    .backgroundColor(this.cPaper())
    .borderRadius(16)
    .borderWidth(1)
    .borderColor(this.cLine())
  }

  @Builder
  HelpSection() {
    Column() {
      Row() {
        Image($r('app.media.ic_lightbulb'))
          .width(14)
          .height(14)
          .fillColor(this.cSub())
          .margin({ right: 6 })
        Text('支持的连接格式')
          .fontSize(12.5)
          .fontWeight(FontWeight.Medium)
          .fontColor(this.cSub())
      }
      .width('100%')
      .margin({ bottom: 10 })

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
    .padding({ left: 19, right: 19, top: 18 })
  }

  @Builder
  TipChip(icon: Resource, label: string) {
    Row() {
      Image(icon)
        .width(13)
        .height(13)
        .fillColor(this.cSub())
        .margin({ right: 6 })
      Text(label)
        .fontSize(11.5)
        .fontColor(this.cSub())
    }
    .height(30)
    .padding({ left: 10, right: 10 })
    .backgroundColor(this.cPaper())
    .borderRadius(9)
    .borderWidth(1)
    .borderColor(this.cLine())
    .margin({ right: 8, bottom: 8 })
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
    const remoteCode = InviteService.normalizeRemoteCode(value);

    this.isInviteInput = Boolean(
      localInvite ||
      (parsedInvite && !parsedInvite.isPresentation && !isPresentation) ||
      remoteCode !== null
    );

    if (localInvite || parsedInvite || isPresentation || remoteCode !== null) {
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

      const remoteCode = InviteService.normalizeRemoteCode(address);
      if (remoteCode) {
        this.statusMessage = '正在解析 9 位远程代码...';
        const resolvedCode = await InviteService.resolveRemoteCode(remoteCode);
        address = resolvedCode.inviteUrl;
        if (enteredPassword.length > 0) {
          setPendingAccessPassword(enteredPassword, resolvedCode.hostId);
        }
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
            const tunnel = await this.startAuthenticatedP2pTunnel(rawInput, inviteUuid, ctx);
            if (!tunnel || !tunnel.localAddress) {
              throw new Error('P2P 打洞直连隧道建立失败，请检查网络或确认主机在线。如果愿意给个机会的话，请先升级到最新版本；若问题仍然存在，欢迎加 QQ 群 1132220579 @群主定向微调。');
            }
            startedTunnelHandle = tunnel.handle;
            address = tunnel.localAddress;
          } else {
            const probePorts: number[] = [this.getEffectivePort()];
            if (!probePorts.includes(DEFAULT_HTTP_PORT)) probePorts.push(DEFAULT_HTTP_PORT);
            if (!probePorts.includes(LEGACY_HTTP_PORT)) probePorts.push(LEGACY_HTTP_PORT);

            const probedCandidates: Set<string> = new Set<string>();
            const probeCandidateList = async (candidates: string[]): Promise<string> => {
              for (const hint of candidates) {
                const endpoint = parseAddressAndPort(hint);
                const base = endpoint.host.includes(':') ? '[' + endpoint.host + ']' : endpoint.host;
                const ports = endpoint.port ? [endpoint.port] : probePorts;
                for (const port of ports) {
                  const candidate = `${base}:${port}`;
                  if (probedCandidates.has(candidate)) {
                    continue;
                  }
                  probedCandidates.add(candidate);
                  try {
                    const info = await new NvHttp(candidate, null, ctx).getServerInfo();
                    if (!inviteUuid || info.uniqueId.toLowerCase() === inviteUuid) {
                      return candidate;
                    }
                  } catch (_e) {
                    continue;
                  }
                }
              }
              return '';
            };

            // 1) 局域网直连快探（lanHints）
            if (hints.length > 0) {
              this.statusMessage = '正在探测局域网主机...';
              address = await probeCandidateList(hints);
            }

            // 2) 信令直连地址解析（InviteService.resolveV1，失败软降级进入 P2P）
            let resolveError = '';
            if (!address && parsedInvite && !parsedInvite.isPresentation) {
              this.statusMessage = '局域网不可达，正在解析直连地址...';
              try {
                const resolved = await InviteService.resolveV1(parsedInvite);
                if (resolved.length > 0) {
                  address = await probeCandidateList(resolved);
                }
              } catch (e) {
                resolveError = (e as Error).message || String(e);
              }
            }

            // 3) P2P 打洞直连隧道（startP2pTunnelWithIdentity）
            if (!address) {
              this.statusMessage = '正在建立 P2P 打洞直连隧道...';
              const tunnel = await this.startAuthenticatedP2pTunnel(rawInput, inviteUuid, ctx);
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
          if (info.uniqueId && result.uuid &&
            info.uniqueId.trim().toLowerCase() !== result.uuid.trim().toLowerCase()) {
            throw new Error('目标主机标识不匹配，已取消自动密码授权。');
          }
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

      if (this.popTimeoutId !== -1) {
        clearTimeout(this.popTimeoutId);
      }
      this.popTimeoutId = setTimeout(() => {
        this.popTimeoutId = -1;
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

  private async startAuthenticatedP2pTunnel(
    inviteUrl: string,
    inviteUuid: string,
    ctx: common.UIAbilityContext
  ): Promise<P2pTunnelSession | null> {
    const certPath = `${ctx.filesDir}/client_cert.pem`;
    const keyPath = `${ctx.filesDir}/client_key.pem`;
    if (!(fileIo.accessSync(certPath) && fileIo.accessSync(keyPath))) {
      const pm = new PairingManager('127.0.0.1', inviteUuid || 'pending', ctx);
      await pm.initialize();
    }
    const readAll = (path: string): Uint8Array => {
      const st = fileIo.statSync(path);
      const buf = new ArrayBuffer(st.size);
      const file = fileIo.openSync(path, fileIo.OpenMode.READ_ONLY);
      try {
        fileIo.readSync(file.fd, buf);
      } finally {
        fileIo.closeSync(file);
      }
      return new Uint8Array(buf);
    };
    const certPem = readAll(certPath);
    const keyPem = readAll(keyPath);
    let pinnedDer: Uint8Array | undefined = undefined;
    if (inviteUuid) {
      const existing = this.computerManager.getComputer(inviteUuid);
      if (existing && existing.serverCert && existing.serverCert.trim().length > 0) {
        const rawBuf = buffer.from(existing.serverCert.trim(), 'base64');
        pinnedDer = new Uint8Array(rawBuf.buffer, rawBuf.byteOffset, rawBuf.length);
      }
    }
    return await InviteService.startP2pTunnelWithIdentity(inviteUrl, certPem, keyPem, pinnedDer);
  }
}

@Builder
export function AddPcPageV2Builder() {
  AddPcPageV2()
}
