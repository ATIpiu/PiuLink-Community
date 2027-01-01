/*
 * Moonlight for HarmonyOS
 * Copyright (C) 2024-2025 Moonlight/AlkaidLab
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 */

import { AppNav } from '../common/AppNav';
import { SuppressWarnings, SuppressWarningsType } from '@ohos.annotation';
import { AppListPageParams, HostWebUiPageParams } from '../common/PageParams';
import { ComputerInfo, selectBestAddress } from '../model/ComputerInfo';
import { ComputerManager } from '../service/ComputerManager';
import { ComputerCard } from '../components/ComputerCard';
import { ComputerListViewModel, ObservableComputer, ComputerDataSource } from '../viewmodel/ComputerViewModel';
import { AppColors, AppSizes, AppSpacing } from '../common/Theme';
import { common, ConfigurationConstant } from '@kit.AbilityKit';
import { buffer } from '@kit.ArkTS';
import { fileIo } from '@kit.CoreFileKit';
import { display } from '@kit.ArkUI';
import { BackgroundImageUtil, BackgroundImageType } from '../utils/BackgroundImageUtil';
import { BackgroundImage } from '../components/BackgroundImage';
import { sensor } from '@kit.SensorServiceKit';
import { OptionPickerDialog, OptionPickerDialogConfig, OptionItem } from '../components/dialogs/OptionPickerDialog';
import { ConfirmDialog, ConfirmDialogConfig, InfoDialog, InfoDialogConfig } from '../components/dialogs/ConfirmDialog';
import { BusinessError } from '@kit.BasicServicesKit';
import { ComputerMenuHelper, ComputerMenuCallbacks } from '../viewmodel/ComputerMenuHelper';
import { PcListActions, PcListUICallbacks } from '../viewmodel/PcListActions';
import { QrShareService } from '../service/network/QrShareService';
import { CustomKeyStore } from '../service/customkey/CustomKeyStore';
import { PcListTitleBar, TitleBarConfig } from '../components/PcListTitleBar';
import { GlassMonitorArt } from '../components/GlassMonitorArt';
import { PinDialogView, AboutDialogView } from '../components/dialogs/PcListDialogs';
import { SettingsBackupService } from '../service/SettingsBackupService';
import {
  HostCompanionService,
  DEFAULT_COMPANION_PORT,
  CompanionDisplayInfo,
  SelectDisplayPayload
} from '../service/HostCompanionService';
import { AutoUnlockService } from '../service/AutoUnlockService';
import { InviteService, P2pTunnelSession } from '../service/InviteService';
import { DeviceAccess } from '../service/DeviceAccess';
import { NvHttp } from '../service/streaming/NvHttp';
import { PairingManager } from '../service/network/PairingManager';
import { setPendingAccessPassword, clearPendingAccessPassword } from '../components/AccessPrompt';
import { DEFAULT_HTTP_PORT, LEGACY_HTTP_PORT } from '../common/NetworkConstants';
import { AddPcPageParams } from './AddPcPageV2';
import { TransferPageParams } from './TransferPage';
import { TerminalPageParams } from './TerminalPage';
import { parseAddressAndPort } from '../utils/NetHelper';
import { StringUtil } from '../utils/StringUtil';
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { ToastQueue } from '../utils/ToastQueue';
import { Logger } from '../common/Logger';
import { UI } from '../common/UI';
import { AnnouncementItem, checkRelease, fetchAnnouncements } from '../service/ReleaseUpdate';
import { bundleManager } from '@kit.AbilityKit';

interface RemoteCodeHistoryItem {
  target: string;
  label: string;
  lastUsedMs: number;
}

const REMOTE_CODE_HISTORY_PREF_KEY = 'piulink.remoteCodeHistory.v1';
const MAX_REMOTE_CODE_HISTORY = 20;

/**
 * 电脑列表页面 (现代化版本)
 *
 * 功能:
 * - 显示已添加的电脑列表
 * - 支持下拉刷新
 * - 支持 mDNS 自动发现
 * - 支持 WOL 唤醒
 * - 支持配对/取消配对
 */
@Component
struct PcListPageV2 {
  @State viewModel: ComputerListViewModel = new ComputerListViewModel();
  @State isRefreshing: boolean = false;
  @State isScanning: boolean = false;
  @State isInitializing: boolean = true;
  @State showPinDialog: boolean = false;
  @State currentPin: string = '';
  @State pairingComputerName: string = '';
  @State backgroundImageUrl: string = '';
  @State showAboutDialog: boolean = false;
  @State isLandscape: boolean = false;  // 横屏检测
  @State screenWidth: number = 0;       // 屏幕宽度
  @State canScanQrCode: boolean = true; // 当前设备是否支持系统扫码
  @State preferSuperScreen: boolean = false;
  @State remarkVersion: number = 0;
  @State private isDarkMode: boolean = false;
  @State private announcements: AnnouncementItem[] = [];
  @State private availableUpdateVersion: string = '';
  @State private quickRemoteCode: string = '';
  @State private quickRemotePassword: string = '';
  @State private isQuickConnecting: boolean = false;
  @State private quickConnectStatus: string = '';
  @State private quickConnectError: string = '';
  @State private remoteCodeHistory: RemoteCodeHistoryItem[] = [];
  @State private showRemoteCodeHistory: boolean = false;
  @StorageProp('topSafeHeight') topSafeHeight: number = 56;  // 动态状态栏安全区高度

  // 自定义设备备注缓存
  private remarkMap: Map<string, string> = new Map<string, string>();

  // 备注编辑弹窗状态
  @State showRemarkDialog: boolean = false;
  @State remarkTargetUuid: string = '';
  @State remarkTargetName: string = '';
  @State remarkInput: string = '';

  // 锁屏自动解锁配置弹窗状态
  @State showAutoUnlockDialog: boolean = false;
  @State autoUnlockTarget: ObservableComputer | null = null;
  @State autoUnlockCredential: string = '';
  @State autoUnlockHasSaved: boolean = false;
  @State autoUnlockBusy: boolean = false;

  // LazyForEach 数据源
  private computerDataSource: ComputerDataSource = new ComputerDataSource();

  private computerManager: ComputerManager = ComputerManager.getInstance();
  private backgroundUtil: BackgroundImageUtil = BackgroundImageUtil.getInstance();
  private backgroundLoadGeneration: number = 0;
  private backgroundPageVisible: boolean = true;
  private disclaimerDialogShowing: boolean = false;
  private displayChangeListener = (displayId: number): void => {
    if (this.backgroundPageVisible) this.reloadBackgroundImage();
  };
  private actions: PcListActions | null = null;

  // 摇一摇相关
  private lastShakeTime: number = 0;
  private shakeThreshold: number = 15; // 加速度阈值
  private shakeCooldown: number = 2000; // 2秒冷却时间

  // CustomDialogController 配置
  private optionPickerDialogConfig: OptionPickerDialogConfig = {
    title: '',
    options: [],
    onSelect: () => {}
  };
  private confirmDialogConfig: ConfirmDialogConfig = {
    title: '',
    message: '',
    confirmButton: { text: '', onClick: () => {} }
  };
  private infoDialogConfig: InfoDialogConfig = {
    title: '',
    content: ''
  };

  // CustomDialogController 实例
  private optionPickerDialogController: CustomDialogController | null = null;
  private confirmDialogController: CustomDialogController | null = null;
  private infoDialogController: CustomDialogController | null = null;

  /**
   * 显示确认弹窗
   */
  private showConfirmDialog(config: ConfirmDialogConfig): void {
    this.confirmDialogConfig = config;
    this.confirmDialogController = new CustomDialogController({
      builder: ConfirmDialog({
        config: this.confirmDialogConfig
      }),
      alignment: DialogAlignment.Center,
      customStyle: true,
      backgroundColor: Color.Transparent,
      // Confirm dialogs require an explicit choice; a mask tap must not
      // silently dismiss the background disclaimer and wedge its state.
      autoCancel: false
    });
    this.confirmDialogController.open();
  }

  /**
   * 显示信息弹窗
   */
  private showInfoDialog(config: InfoDialogConfig): void {
    this.infoDialogConfig = config;
    this.infoDialogController = new CustomDialogController({
      builder: InfoDialog({
        config: this.infoDialogConfig
      }),
      alignment: DialogAlignment.Center,
      customStyle: true,
      backgroundColor: Color.Transparent
    });
    this.infoDialogController.open();
  }

  private ensureActions(): PcListActions {
    if (!this.actions) {
      this.actions = new PcListActions({
        showConfirmDialog: (config: ConfirmDialogConfig) => this.showConfirmDialog(config),
        showInfoDialog: (config: InfoDialogConfig) => this.showInfoDialog(config),
        syncViewModel: () => { this.syncViewModelFromManager(); },
        showPinDialog: (pin: string, computerName: string) => {
          this.currentPin = pin;
          this.pairingComputerName = computerName;
          this.showPinDialog = true;
        },
        hidePinDialog: () => { this.showPinDialog = false; }
      } as PcListUICallbacks);
    }
    return this.actions;
  }

  aboutToAppear(): void {
    this.backgroundPageVisible = true;
    // Initialize actions first so card taps / quick stream / pairing never hit null this.actions
    // even if a platform capability probe throws during aboutToAppear on HarmonyOS 7.0+.
    this.ensureActions();
    try {
      // 先设置 context 以便后续使用本地缓存（aboutToAppear 期间组件未挂载，走全局 UI 载体取 context）
      const context = UI.get().getHostContext() as common.UIAbilityContext;
      this.isDarkMode = context?.config?.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
      if (context) {
        this.backgroundUtil.setContext(context);
      }
    } catch (e) {
      Logger.warn('PcListPageV2', '初始化 UI 上下文失败', e);
      this.isDarkMode = false;
    }
    try {
      display.on('change', this.displayChangeListener);
    } catch (e) {
      Logger.warn('PcListPageV2', '屏幕方向监听不可用', e);
    }
    try {
      this.canScanQrCode = QrShareService.isScanQrCodeSupported();
    } catch (e) {
      Logger.warn('PcListPageV2', '扫码能力检测不可用', e);
      this.canScanQrCode = false;
    }

    this.initializeAsync();
    this.loadBackgroundImage();
    this.startShakeDetection();
    this.loadNoticesAndUpdates();
    this.loadRemoteCodeHistory();
  }

  private formatRemoteCodeSpaced(raw: string): string {
    const digits = raw.replace(/[^0-9]/g, '');
    if (digits.length === 9) {
      return `${digits.slice(0, 3)} ${digits.slice(3, 6)} ${digits.slice(6, 9)}`;
    }
    return raw;
  }

  private formatHistoryRelTime(ms: number): string {
    if (!ms || ms <= 0) {
      return '';
    }
    const diff = Math.max(0, Math.floor((Date.now() - ms) / 1000));
    if (diff < 60) {
      return '刚刚';
    }
    if (diff < 3600) {
      return `${Math.floor(diff / 60)} 分钟前`;
    }
    if (diff < 86400) {
      return `${Math.floor(diff / 3600)} 小时前`;
    }
    return `${Math.floor(diff / 86400)} 天前`;
  }

  private async loadRemoteCodeHistory(): Promise<void> {
    try {
      const raw = await PreferencesUtil.get<string>(REMOTE_CODE_HISTORY_PREF_KEY, '[]');
      const parsed = JSON.parse(raw || '[]') as RemoteCodeHistoryItem[];
      if (Array.isArray(parsed)) {
        this.remoteCodeHistory = parsed
          .filter((it: RemoteCodeHistoryItem) => it && typeof it.target === 'string' && it.target.trim().length > 0)
          .slice(0, MAX_REMOTE_CODE_HISTORY);
      }
    } catch (_) {
      this.remoteCodeHistory = [];
    }
  }

  private async saveRemoteCodeHistory(list: RemoteCodeHistoryItem[]): Promise<void> {
    const next = list.slice(0, MAX_REMOTE_CODE_HISTORY);
    this.remoteCodeHistory = next;
    try {
      await PreferencesUtil.put(REMOTE_CODE_HISTORY_PREF_KEY, JSON.stringify(next));
    } catch (_) {
    }
  }

  private async recordRemoteCodeHistory(code: string, label: string): Promise<void> {
    const trimmed = code.trim();
    if (!trimmed) {
      return;
    }
    const key = trimmed.toLowerCase();
    const prev = this.remoteCodeHistory.find((it: RemoteCodeHistoryItem) => it.target.toLowerCase() === key);
    const nextLabel = label.trim() || (prev ? prev.label : `远程设备 ${this.formatRemoteCodeSpaced(trimmed)}`);
    const entry: RemoteCodeHistoryItem = {
      target: trimmed,
      label: nextLabel,
      lastUsedMs: Date.now()
    };
    const filtered = this.remoteCodeHistory.filter((it: RemoteCodeHistoryItem) => it.target.toLowerCase() !== key);
    await this.saveRemoteCodeHistory([entry, ...filtered]);
  }

  private async removeRemoteCodeHistory(target: string): Promise<void> {
    const key = target.trim().toLowerCase();
    const next = this.remoteCodeHistory.filter((it: RemoteCodeHistoryItem) => it.target.toLowerCase() !== key);
    await this.saveRemoteCodeHistory(next);
  }

  private async clearRemoteCodeHistory(): Promise<void> {
    await this.saveRemoteCodeHistory([]);
  }

  private async loadNoticesAndUpdates(): Promise<void> {
    try {
      const dismissedRaw = await PreferencesUtil.get<string>('dismissed_announcement_ids', '[]');
      const dismissed: string[] = JSON.parse(dismissedRaw || '[]') as string[];
      const items = await fetchAnnouncements();
      this.announcements = items.filter((it) => !dismissed.includes(it.id));
    } catch (_) {
    }
    try {
      const skipped = (await PreferencesUtil.get<string>('skipped_update_version', '')).trim();
      const info = bundleManager.getBundleInfoForSelfSync(bundleManager.BundleFlag.GET_BUNDLE_INFO_DEFAULT);
      const rel = await checkRelease(info.versionName);
      if (rel && rel.version && rel.version !== skipped) {
        this.availableUpdateVersion = rel.version;
      } else {
        this.availableUpdateVersion = '';
      }
    } catch (_) {
    }
  }

  private async dismissAnnouncementItem(id: string): Promise<void> {
    const idsToDismiss: string[] = [];
    for (const item of this.announcements) {
      if (item.id && !idsToDismiss.includes(item.id)) {
        idsToDismiss.push(item.id);
      }
    }
    if (id && !idsToDismiss.includes(id)) {
      idsToDismiss.push(id);
    }
    this.announcements = [];
    try {
      const dismissedRaw = await PreferencesUtil.get<string>('dismissed_announcement_ids', '[]');
      const dismissed: string[] = JSON.parse(dismissedRaw || '[]') as string[];
      let changed = false;
      for (const itemId of idsToDismiss) {
        if (!dismissed.includes(itemId)) {
          dismissed.push(itemId);
          changed = true;
        }
      }
      if (changed) {
        await PreferencesUtil.put('dismissed_announcement_ids', JSON.stringify(dismissed));
      }
    } catch (_) {
    }
  }

  private async skipUpdateVersion(version: string): Promise<void> {
    this.availableUpdateVersion = '';
    try {
      await PreferencesUtil.put('skipped_update_version', version);
      ToastQueue.show({ message: `已跳过版本 v${version}` });
    } catch (_) {
    }
  }

  @Builder
  QuickCodeConnectCard() {
    Column() {
      Column() {
        if (this.isDarkMode) {
          Row()
            .width('100%')
            .height(1)
            .backgroundColor('#1FFFFFFF')
        }
        Column({ space: 10 }) {
          Row({ space: 8 }) {
            Row()
              .width(3.5)
              .height(15)
              .borderRadius(2)
              .linearGradient({
                angle: 180,
                colors: [['#5B88F8', 0.0], ['#3261E7', 1.0]]
              })
            Text('连接到另一台电脑')
              .fontSize(15)
              .fontWeight(FontWeight.Bold)
              .fontColor(this.cText())
            Blank()
            Button({ type: ButtonType.Normal }) {
              Text(this.remoteCodeHistory.length > 0
                ? `连接历史 (${this.remoteCodeHistory.length}) ${this.showRemoteCodeHistory ? '▴' : '▾'}`
                : `连接历史 ${this.showRemoteCodeHistory ? '▴' : '▾'}`)
                .fontSize(11.5)
                .fontColor(this.cBlue())
            }
            .height(26)
            .padding({ left: 8, right: 8 })
            .borderRadius(8)
            .backgroundColor(this.cTint())
            .onClick(() => {
              this.showRemoteCodeHistory = !this.showRemoteCodeHistory;
            })
          }
          .width('100%')
          .alignItems(VerticalAlign.Center)

          Text('在对方电脑的 PiuLink 首页找到「本机远控码」和「临时密码」，填入下方即可连接。')
            .fontSize(12)
            .lineHeight(17)
            .fontColor(this.cSub())
            .width('100%')

        if (this.showRemoteCodeHistory) {
          Column({ space: 6 }) {
            if (this.remoteCodeHistory.length === 0) {
              Text('暂无 9 位远控码连接历史')
                .fontSize(12)
                .fontColor(this.cMute())
                .padding({ top: 8, bottom: 8 })
            } else {
              ForEach(this.remoteCodeHistory.slice(0, 10), (item: RemoteCodeHistoryItem) => {
                Row({ space: 8 }) {
                  Column({ space: 2 }) {
                    Row({ space: 6 }) {
                      Text(this.formatRemoteCodeSpaced(item.target))
                        .fontSize(13.5)
                        .fontWeight(FontWeight.Medium)
                        .fontColor(this.cText())
                      Text('9位远控码')
                        .fontSize(10)
                        .fontColor(this.cBlue())
                        .backgroundColor(this.cSoft())
                        .borderRadius(6)
                        .padding({ left: 5, right: 5, top: 1, bottom: 1 })
                    }
                    if (this.formatHistoryRelTime(item.lastUsedMs).length > 0) {
                      Text(this.formatHistoryRelTime(item.lastUsedMs))
                        .fontSize(11)
                        .fontColor(this.cMute())
                    }
                  }
                  .alignItems(HorizontalAlign.Start)
                  .layoutWeight(1)
                  .onClick(() => {
                    this.quickRemoteCode = this.formatRemoteCodeSpaced(item.target);
                    this.showRemoteCodeHistory = false;
                  })

                  Button({ type: ButtonType.Normal }) {
                    Text('连接')
                      .fontSize(11.5)
                      .fontColor('#FFFFFF')
                  }
                  .height(28)
                  .padding({ left: 10, right: 10 })
                  .borderRadius(7)
                  .backgroundColor('#3261E7')
                  .enabled(!this.isQuickConnecting)
                  .onClick(() => {
                    this.quickRemoteCode = this.formatRemoteCodeSpaced(item.target);
                    this.showRemoteCodeHistory = false;
                    this.connectByQuickRemoteCode();
                  })

                  Button({ type: ButtonType.Normal }) {
                    Text('×')
                      .fontSize(14)
                      .fontColor(this.cMute())
                  }
                  .width(28)
                  .height(28)
                  .borderRadius(7)
                  .backgroundColor(this.cSoft())
                  .onClick(() => {
                    this.removeRemoteCodeHistory(item.target);
                  })
                }
                .width('100%')
                .padding({ left: 8, right: 8, top: 6, bottom: 6 })
                .borderRadius(8)
                .backgroundColor(this.cSoft())
              }, (item: RemoteCodeHistoryItem) => `${item.target}_${item.lastUsedMs}`)

              Row() {
                Blank()
                Button({ type: ButtonType.Normal }) {
                  Text('清空历史')
                    .fontSize(11.5)
                    .fontColor('#C7424B')
                }
                .height(26)
                .padding({ left: 8, right: 8 })
                .backgroundColor(Color.Transparent)
                .onClick(() => {
                  this.clearRemoteCodeHistory();
                })
              }
              .width('100%')
            }
          }
          .width('100%')
          .padding(8)
          .borderRadius(10)
          .border({ width: 1, color: this.cLine() })
        }

        Row({ space: 8 }) {
          TextInput({ placeholder: '对方的 9 位远控码，如 123 456 789（也可粘贴邀请链接 / IP）', text: this.quickRemoteCode })
            .layoutWeight(1)
            .height(40)
            .fontSize(13.5)
            .fontColor(this.cText())
            .caretColor(this.cBlue())
            .placeholderColor(this.cMute())
            .placeholderFont({ size: 12.5 })
            .backgroundColor(this.cSoft())
            .borderRadius(10)
            .border({ width: 1, color: this.quickConnectError.length > 0 ? '#C7424B' : this.cLine() })
            .padding({ left: 10, right: 10 })
            .enabled(!this.isQuickConnecting)
            .onChange((value: string) => {
              this.quickRemoteCode = value;
              if (this.quickConnectError.length > 0) {
                this.quickConnectError = '';
              }
            })
            .onSubmit(() => {
              this.connectByQuickRemoteCode();
            })

          Button({ type: ButtonType.Normal }) {
            Row({ space: 5 }) {
              if (this.isQuickConnecting) {
                LoadingProgress()
                  .width(14)
                  .height(14)
                  .color('#FFFFFF')
              }
              Text(this.isQuickConnecting ? (this.quickConnectStatus || '连接中') : '连接')
                .fontSize(13.5)
                .fontWeight(FontWeight.Medium)
                .fontColor('#FFFFFF')
            }
            .justifyContent(FlexAlign.Center)
          }
          .height(40)
          .padding({ left: 16, right: 16 })
          .borderRadius(10)
          .linearGradient({
            angle: 135,
            colors: [['#4473F2', 0.0], ['#3261E7', 1.0]]
          })
          .shadow({
            radius: 8,
            color: this.isDarkMode ? '#441B45B5' : '#2B3261E7',
            offsetX: 0,
            offsetY: 3
          })
          .opacity(this.quickRemoteCode.trim().length > 0 && !this.isQuickConnecting ? 1.0 : 0.45)
          .enabled(this.quickRemoteCode.trim().length > 0 && !this.isQuickConnecting)
          .onClick(() => {
            this.connectByQuickRemoteCode();
          })
        }
        .width('100%')

        TextInput({ placeholder: '对方的临时密码或固定密码（已信任的设备可不填）', text: this.quickRemotePassword })
          .type(InputType.Password)
          .showPasswordIcon(true)
          .maxLength(128)
          .width('100%')
          .height(38)
          .fontSize(13)
          .fontColor(this.cText())
          .caretColor(this.cBlue())
          .placeholderColor(this.cMute())
          .placeholderFont({ size: 12.5 })
          .backgroundColor(this.cSoft())
          .borderRadius(10)
          .border({ width: 1, color: this.cLine() })
          .padding({ left: 10, right: 10 })
          .enabled(!this.isQuickConnecting)
          .onChange((value: string) => {
            this.quickRemotePassword = value;
          })
          .onSubmit(() => {
            if (this.quickRemoteCode.trim().length > 0) {
              this.connectByQuickRemoteCode();
            }
          })

        if (this.quickConnectError.length > 0) {
          Text(this.quickConnectError)
            .fontSize(12)
            .fontColor(this.isDarkMode ? '#FF949A' : '#C7424B')
            .width('100%')
        }
        }
        .width('100%')
        .padding(14)
      }
      .width('100%')
      .clip(true)
      .backgroundColor(this.cPaper())
      .borderRadius(16)
      .border({ width: 1, color: this.cLine() })
      .shadow(this.isDarkMode
        ? { radius: 14, color: '#52040812', offsetX: 0, offsetY: 5 }
        : { radius: 10, color: '#0B162C53', offsetX: 0, offsetY: 3 })
    }
    .width('100%')
    .padding({ left: 19, right: 19, bottom: 10 })
  }

  private async startQuickP2pTunnel(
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

  private async connectByQuickRemoteCode(): Promise<void> {
    if (this.isQuickConnecting) {
      return;
    }
    const rawTrimmed = this.quickRemoteCode.trim();
    const normalized = InviteService.normalizeRemoteCode(rawTrimmed);
    if (!normalized) {
      if (rawTrimmed.length > 0) {
        const enteredPwd = this.quickRemotePassword.trim();
        if (enteredPwd.length > 0) {
          setPendingAccessPassword(enteredPwd);
        }
        AppNav.push('AddPcPageV2', { initialInput: rawTrimmed } as AddPcPageParams);
        return;
      }
      this.quickConnectError = '请输入对方的 9 位远控码、邀请链接或 IP';
      return;
    }
    this.showRemoteCodeHistory = false;
    this.recordRemoteCodeHistory(normalized, '');
    this.isQuickConnecting = true;
    this.quickConnectError = '';
    this.quickConnectStatus = '解析中...';
    const enteredPwd = this.quickRemotePassword.trim();
    let startedTunnelHandle = -1;
    try {
      const resolved = await InviteService.resolveRemoteCode(normalized);
      if (enteredPwd.length > 0) {
        setPendingAccessPassword(enteredPwd, resolved.hostId);
      } else {
        clearPendingAccessPassword();
      }

      const ctx = UI.get().getHostContext() as common.UIAbilityContext;
      const localInvite = DeviceAccess.parseInvite(resolved.inviteUrl);
      const parsedInvite = InviteService.parseInvite(resolved.inviteUrl);
      const hints: string[] = localInvite
        ? localInvite.hints
        : (parsedInvite ? parsedInvite.lanHints : []);
      const inviteUuid = resolved.hostId.toLowerCase();

      const probePorts: number[] = [DEFAULT_HTTP_PORT, LEGACY_HTTP_PORT];
      const probedCandidates: Set<string> = new Set<string>();
      const probeCandidateList = async (candidates: string[]): Promise<string> => {
        for (const hint of candidates) {
          const endpoint = parseAddressAndPort(hint);
          const base = endpoint.host.includes(':') ? `[${endpoint.host}]` : endpoint.host;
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

      let address = '';
      if (hints.length > 0) {
        this.quickConnectStatus = '探测中...';
        address = await probeCandidateList(hints);
      }
      if (!address && parsedInvite && !parsedInvite.isPresentation) {
        try {
          const resolvedAddrs = await InviteService.resolveV1(parsedInvite);
          if (resolvedAddrs.length > 0) {
            address = await probeCandidateList(resolvedAddrs);
          }
        } catch (_e) {
          // 软降级进入 P2P
        }
      }
      if (!address) {
        this.quickConnectStatus = '打洞中...';
        const tunnel = await this.startQuickP2pTunnel(resolved.inviteUrl, inviteUuid, ctx);
        if (tunnel && tunnel.localAddress) {
          startedTunnelHandle = tunnel.handle;
          address = tunnel.localAddress;
        }
      }
      if (!address) {
        throw new Error('当前网络无法直连该主机，请确认对方主机在线');
      }

      const result = await this.computerManager.addComputer(address);
      if (!result) {
        throw new Error('无法连接到主机，请确认主机服务已启动');
      }
      if (result.uuid.toLowerCase() !== inviteUuid) {
        throw new Error('目标主机标识与远程代码不匹配');
      }
      if (localInvite) {
        DeviceAccess.rememberInvite(localInvite);
      }
      if (startedTunnelHandle > 0) {
        this.computerManager.registerP2pTunnel(result.uuid, startedTunnelHandle);
        startedTunnelHandle = -1;
      }
      if (result.inviteLink !== resolved.inviteUrl) {
        await this.computerManager.updateComputer(result.uuid, { inviteLink: resolved.inviteUrl });
      }
      await this.syncViewModelFromManager();
      const target = this.viewModel.computers.find(
        (c: ObservableComputer) => c.uuid.toLowerCase() === result.uuid.toLowerCase()
      );
      this.quickRemoteCode = '';
      this.quickRemotePassword = '';
      if (target) {
        this.ensureActions().handleQuickStream(target);
      } else {
        clearPendingAccessPassword();
        ToastQueue.show({ message: '主机已添加', duration: 1500 });
      }
    } catch (err) {
      if (startedTunnelHandle > 0) {
        InviteService.stopP2pTunnel(startedTunnelHandle);
      }
      clearPendingAccessPassword();
      const msg = (err as Error).message || '远程代码连接失败';
      this.quickConnectError = msg;
      ToastQueue.show({ message: msg, duration: 2500 });
    } finally {
      this.isQuickConnecting = false;
      this.quickConnectStatus = '';
    }
  }

  @Builder
  NoticesBanner() {
    if (this.availableUpdateVersion.length > 0 || this.announcements.length > 0) {
      Column({ space: 8 }) {
        if (this.availableUpdateVersion.length > 0) {
          Row({ space: 10 }) {
            Column({ space: 2 }) {
              Text(`发现新版本 v${this.availableUpdateVersion}`)
                .fontSize(13.5)
                .fontWeight(FontWeight.Medium)
                .fontColor(this.cText())
              Text('建议更新以获取最新修复与体验优化。')
                .fontSize(12)
                .fontColor(this.cSub())
            }
            .layoutWeight(1)
            .alignItems(HorizontalAlign.Start)

            Row({ space: 6 }) {
              Button('立即更新')
                .fontSize(12)
                .height(30)
                .backgroundColor('#3261E7')
                .fontColor('#FFFFFF')
                .borderRadius(8)
                .onClick(() => { AppNav.push('UpdatePage'); })
              Button('跳过此版本')
                .fontSize(12)
                .height(30)
                .backgroundColor(this.isDarkMode ? '#222C3E' : '#F1F4F9')
                .fontColor(this.cText())
                .borderRadius(8)
                .onClick(() => { this.skipUpdateVersion(this.availableUpdateVersion); })
            }
          }
          .width('100%')
          .padding(12)
          .borderRadius(14)
          .backgroundColor(this.isDarkMode ? '#18243A' : '#EEF3FF')
          .border({ width: 1, color: this.isDarkMode ? '#304673' : '#C9D7FA' })
        }

        ForEach(this.announcements.slice(0, 1), (item: AnnouncementItem) => {
          Row({ space: 10 }) {
            Column({ space: 2 }) {
              Text(item.title)
                .fontSize(13.5)
                .fontWeight(FontWeight.Medium)
                .fontColor(this.cText())
              Text(item.body)
                .fontSize(12)
                .fontColor(this.cSub())
                .lineHeight(18)
            }
            .layoutWeight(1)
            .alignItems(HorizontalAlign.Start)

            Button('×')
              .fontSize(16)
              .width(28)
              .height(28)
              .backgroundColor(Color.Transparent)
              .fontColor(this.cSub())
              .onClick(() => { this.dismissAnnouncementItem(item.id); })
          }
          .width('100%')
          .padding(12)
          .borderRadius(14)
          .backgroundColor(this.isDarkMode ? '#181F2E' : '#FFFFFF')
          .border({ width: 1, color: this.isDarkMode ? '#2C374B' : '#E5EAF1' })
        }, (item: AnnouncementItem) => item.id)
      }
      .width('100%')
      .padding({ left: 19, right: 19, bottom: 10 })
    }
  }

  private setBackgroundImage(value: string): void {
    this.backgroundImageUrl = value;
    AppStorage.setOrCreate<string>('globalBackgroundImageUrl', value);
  }

  private async loadBackgroundImage(forceRefresh: boolean = false): Promise<void> {
    const generation = ++this.backgroundLoadGeneration;
    try {
      // 先检查背景图类型，如果是 NONE 则不加载
      const bgType = await this.backgroundUtil.getBackgroundImageType();
      if (generation !== this.backgroundLoadGeneration) return;
      if (bgType === BackgroundImageType.NONE) {
        this.setBackgroundImage('');
        return;
      }

      // 首次冷启动不弹出壁纸免责声明，默认保持内置主题背景；
      // 仅当用户在设置中主动确认免责声明后才加载在线壁纸。
      const disclaimerAccepted = await this.backgroundUtil.isDisclaimerAccepted();
      if (generation !== this.backgroundLoadGeneration) return;
      if (!disclaimerAccepted) {
        this.setBackgroundImage('');
        return;
      }

      const value = await this.backgroundUtil.loadBackgroundImageUrl(forceRefresh);
      // Keep the current background until a verified replacement is ready;
      // a failed refresh must not blank the screen or the stream mask.
      if (generation === this.backgroundLoadGeneration && value) this.setBackgroundImage(value);
    } catch (err) {
      // 忽略错误
    }
  }

  /**
   * 页面返回时重新加载背景图设置
   * 用户可能在设置页面更改了背景图类型
   */
  private async reloadBackgroundImage(): Promise<void> {
    const generation = this.backgroundLoadGeneration;
    try {
      // 检查类型是否发生变化
      const typeChanged = await this.backgroundUtil.reload();
      if (!this.backgroundPageVisible || generation !== this.backgroundLoadGeneration) return;
      const currentType = await this.backgroundUtil.getBackgroundImageType();
      if (!this.backgroundPageVisible || generation !== this.backgroundLoadGeneration) return;
      if (currentType === BackgroundImageType.NONE) {
        this.backgroundLoadGeneration++;
        this.setBackgroundImage('');
      } else if (typeChanged) {
        await this.loadBackgroundImage();
      }
    } catch (err) {
      // 忽略错误
    }
  }

  /**
   * 显示背景图免责声明弹窗
   */
  private showBackgroundDisclaimerDialog(): void {
    if (this.disclaimerDialogShowing) return;
    this.disclaimerDialogShowing = true;
    const config: ConfirmDialogConfig = {
      title: '背景壁纸功能说明',
      message: this.backgroundUtil.getDisclaimerText(),
      cancelButton: {
        text: '关闭壁纸',
        onClick: async () => {
          this.disclaimerDialogShowing = false;
          // 用户选择关闭壁纸，设置为 NONE
          await this.backgroundUtil.setDisclaimerAccepted();
          await this.backgroundUtil.disableBackgroundImage();
          this.backgroundLoadGeneration++;
          this.setBackgroundImage('');
        }
      },
      confirmButton: {
        text: '知悉并继续',
        onClick: async () => {
          this.disclaimerDialogShowing = false;
          // 用户同意，保存状态并加载壁纸
          await this.backgroundUtil.setDisclaimerAccepted();
          this.loadBackgroundImageAfterDisclaimer();
        }
      }
    };
    this.showConfirmDialog(config);
  }

  /**
   * 免责声明确认后加载背景图
   */
  private async loadBackgroundImageAfterDisclaimer(): Promise<void> {
    await this.loadBackgroundImage();
  }

  private async initializeAsync(): Promise<void> {
    try {
      const context = UI.get().getHostContext() as common.UIAbilityContext;
      await this.computerManager.init(context);

      this.computerManager.setOnComputerListChangedListener(() => {
        this.syncViewModelFromManager();
      });

      this.syncViewModelFromManager();
      this.computerManager.startBackgroundScan();

      this.isInitializing = false;

      // 异步刷新状态
      this.computerManager.refreshAllComputers().then(() => {
        this.syncViewModelFromManager();
        // 启动轮询
        this.computerManager.startPolling();
      }).catch((err: Error) => {
        Logger.error('PcListPageV2', '[MOONLIGHT] PcListPage: 刷新失败', err);
        // 启动轮询
        this.computerManager.startPolling();
      });
    } catch (err) {
      Logger.error('PcListPageV2', 'PcListPage: 初始化失败', err);
      this.isInitializing = false;
    }
  }

  /**
   * 首次安装检测：如果电脑列表为空且未提示过，弹窗询问是否从备份恢复
   */
  private async checkFirstLaunchRestore(): Promise<void> {
    try {
      const prompted = await PreferencesUtil.get<boolean>('backup_restore_prompted', false);
      if (prompted) return;

      // 标记已提示（无论用户是否恢复）
      await PreferencesUtil.put('backup_restore_prompted', true);

      if (this.viewModel.computers.length > 0) return;

      this.showConfirmDialog({
        title: '恢复设置',
        message: '检测到首次使用，是否从备份文件恢复设置？',
        confirmButton: {
          text: '选择备份文件',
          onClick: async () => {
            await SettingsBackupService.importFromFile();
          }
        },
        cancelButton: {
          text: '跳过',
          onClick: () => {}
        }
      });
    } catch (e) {
      // 静默忽略
    }
  }

  private async syncViewModelFromManager(): Promise<void> {
    const computers = await this.computerManager.getComputers();

    // 创建 UUID 到电脑信息的映射
    const computerMap = new Map<string, ComputerInfo>();
    for (const c of computers) {
      computerMap.set(c.uuid, c);
    }

    // 获取现有的 ObservableComputer 列表
    const existingMap = new Map<string, ObservableComputer>();
    for (const oc of this.viewModel.computers) {
      existingMap.set(oc.uuid, oc);
    }

    // 构建新的列表，复用现有对象以避免重新渲染
    const newList: ObservableComputer[] = [];
    let hasChanges = false;
    let shouldRefreshComputerList = false;

    for (const c of computers) {
      const existing = existingMap.get(c.uuid);
      if (existing) {
        const previousOnlineTransitionVersion = existing.onlineTransitionVersion;
        const previousIsOnline = existing.isOnline;
        const previousPairState = existing.pairState;
        const previousName = existing.name;
        // 更新现有对象的属性（@Observed 会处理响应式更新）
        existing.updateFrom(c);
        if (
          existing.onlineTransitionVersion !== previousOnlineTransitionVersion ||
          existing.isOnline !== previousIsOnline ||
          existing.pairState !== previousPairState ||
          existing.name !== previousName
        ) {
          shouldRefreshComputerList = true;
        }
        newList.push(existing);
        existingMap.delete(c.uuid);
      } else {
        // 新电脑，创建新对象
        newList.push(new ObservableComputer(c));
        hasChanges = true;
      }
    }

    // 如果有电脑被删除
    if (existingMap.size > 0) {
      hasChanges = true;
    }

    // 电脑数量、排序或上线动效事件变化时才替换数组
    if (hasChanges || this.viewModel.computers.length !== newList.length || shouldRefreshComputerList) {
      // 排序：在线已配对 > 在线未配对 > 离线，同优先级按名称排序
      newList.sort((a, b) => {
        const getPriority = (c: ObservableComputer): number => {
          if (c.isOnline && c.isPaired) return 0;  // 在线已配对
          if (c.isOnline) return 1;                  // 在线未配对
          return 2;                                   // 离线
        };
        const pa = getPriority(a);
        const pb = getPriority(b);
        if (pa !== pb) {
          return pa - pb;
        }
        return a.name.localeCompare(b.name);
      });
      this.viewModel.computers = newList;
      // 同步更新 LazyForEach 数据源
      this.computerDataSource.reloadData(newList);
    }

    // 更新缓存的统计值，确保 UI 显示正确
    this.viewModel.computerCount = newList.length;
    this.viewModel.onlineCount = newList.filter(c => c.isOnline).length;
    await this.loadComputerPreferences(newList);
  }

  private async loadComputerPreferences(list: ObservableComputer[]): Promise<void> {
    try {
      this.preferSuperScreen = await PreferencesUtil.get<boolean>('piulink.smartDisplay', false);
      AppStorage.setOrCreate<boolean>('smartDisplay', this.preferSuperScreen);
      let changed = false;
      for (const c of list) {
        const saved = await PreferencesUtil.get<string>(`piulink.remark.${c.uuid}`, '');
        if (this.remarkMap.get(c.uuid) !== saved) {
          this.remarkMap.set(c.uuid, saved);
          changed = true;
        }
      }
      if (changed) {
        this.remarkVersion++;
      }
    } catch (_e) {
      // 忽略偏好读取异常
    }
  }

  private getComputerRemark(uuid: string, _version: number): string {
    return this.remarkMap.get(uuid) || '';
  }

  aboutToDisappear(): void {
    this.backgroundPageVisible = false;
    try { display.off('change', this.displayChangeListener); } catch (e) {}
    this.backgroundLoadGeneration++;
    this.backgroundUtil.cancelPendingLoad();
    this.computerManager.stopBackgroundScan();
    this.computerManager.stopPolling();
    this.stopShakeDetection();
  }

  onPageShow(): void {
    this.backgroundPageVisible = true;
    // 页面再次显示时启动轮询
    this.computerManager.startPolling();
    if (!this.isInitializing) {
      // 先同步当前数据
      this.syncViewModelFromManager();
      // 立即刷新一次状态（异步），确保显示最新的游戏运行状态
      this.computerManager.refreshAllComputers().then(() => {
        this.syncViewModelFromManager();
      }).catch((err: Error) => {
        Logger.warn('PcListPageV2', '[MOONLIGHT] PcListPage: 刷新失败', err);
      });
      // 重新加载背景图设置（用户可能在设置中更改了背景图类型）
      // 注意：首次加载时 aboutToAppear 已调用 loadBackgroundImage，不需要重复
      this.reloadBackgroundImage();
    }
    // 重新启动摇一摇检测
    this.startShakeDetection();
  }

  onPageHide(): void {
    this.backgroundPageVisible = false;
    // 页面隐藏时停止轮询（节省资源）
    this.computerManager.stopPolling();
    // 停止摇一摇检测
    this.stopShakeDetection();
  }

  // 启动摇一摇检测
  private startShakeDetection(): void {
    try {
      sensor.on(sensor.SensorId.ACCELEROMETER, (data) => {
        const x = data.x;
        const y = data.y;
        const z = data.z;
        const acceleration = Math.sqrt(x * x + y * y + z * z);

        // 检测是否超过阈值（摇一摇动作）
        // 正常重力加速度约为9.8，需要减去
        const shakeForce = Math.abs(acceleration - 9.8);

        if (shakeForce > this.shakeThreshold) {
          const now = Date.now();
          // 冷却时间检查，防止连续触发
          if (now - this.lastShakeTime > this.shakeCooldown) {
            this.lastShakeTime = now;
            this.refreshWallpaper();
          }
        }
      }, { interval: 100000000 }); // 100ms 采样间隔
    } catch (err) {
      // 某些设备可能不支持加速度传感器
    }
  }

  // 停止摇一摇检测
  private stopShakeDetection(): void {
    try {
      sensor.off(sensor.SensorId.ACCELEROMETER);
    } catch (err) {
      // 忽略错误
    }
  }

  // moveAbilityToBackground 在 2in1/早期 tablet 上不可用，返回键兜底由系统默认行为接管
  @SuppressWarnings({ rules: [SuppressWarningsType.SYSCAP] })
  private moveSelfToBackground(): void {
    try {
      // Promise 拒绝单独兜底（try-catch 只覆盖同步异常）；失败保持前台，
      // 返回键语义不变（return true 拦截系统默认退出）
      (UI.get().getHostContext() as common.UIAbilityContext).moveAbilityToBackground()
        .catch((err: Error) => {
          Logger.warn('PcListPageV2', `moveAbilityToBackground failed: ${err.message}`);
        });
    } catch (err) {
      // 退后台失败时保持前台，系统返回键行为不受影响
      Logger.warn('PcListPageV2', `moveAbilityToBackground failed: ${JSON.stringify(err)}`);
    }
  }

  private cBg(): string { return this.isDarkMode ? '#0E1420' : '#F5F7FB'; }
  private cPaper(): string { return this.isDarkMode ? '#181F2E' : '#FFFFFF'; }
  private cSoft(): string { return this.isDarkMode ? '#222C3E' : '#F1F4F9'; }
  private cText(): string { return this.isDarkMode ? '#F0F4FF' : '#182238'; }
  private cSub(): string { return this.isDarkMode ? '#B1BDD1' : '#5D6C82'; }
  private cMute(): string { return this.isDarkMode ? '#96A7BF' : '#718096'; }
  private cLine(): string { return this.isDarkMode ? '#2C374B' : '#E5EAF1'; }
  private cBlue(): string { return this.isDarkMode ? '#94B7FF' : '#3261E7'; }
  private cTint(): string { return this.isDarkMode ? '#20365A' : '#EDF3FF'; }
  private cVeil(): string { return this.isDarkMode ? '#88050913' : '#47162544'; }

  build() {
    NavDestination() {
    Stack() {
      // 背景图层
      BackgroundImage({ imageUrl: this.backgroundImageUrl, imageOpacity: 0.7 })

      // 顶部柔和蓝/青环境光
      Column()
        .width('100%')
        .height(220)
        .position({ x: 0, y: 0 })
        .radialGradient({
          center: ['50%', '0%'],
          radius: '92%',
          colors: this.isDarkMode
            ? [['#243261E7', 0.0], ['#102CA5C8', 0.5], ['#000E1420', 1.0]]
            : [['#1A3261E7', 0.0], ['#0C2CA5C8', 0.5], ['#00F5F7FB', 1.0]]
        })
        .hitTestBehavior(HitTestMode.None)

      // 主内容
      Column() {
        // 标题栏
        PcListTitleBar({
          onlineCount: this.viewModel.onlineCount,
          totalCount: this.viewModel.computerCount,
          config: {
            onlineCount: this.viewModel.onlineCount,
            totalCount: this.viewModel.computerCount,
            showScanImport: true,
            onAboutClick: () => { this.showAboutDialog = true; },
            onScanImport: () => { this.scanAndImportKeys(); },
            onAddComputer: () => { AppNav.push('AddPcPageV2'); },
            onSettings: () => { AppNav.push('SettingsPageV2'); },
            onSettingsClick: () => { AppNav.push('SettingsPageV2'); }
          } as TitleBarConfig
        })

        this.NoticesBanner()

        this.QuickCodeConnectCard()

        // 电脑列表或空状态
        if (this.isInitializing) {
          this.LoadingState()
        } else if (this.viewModel.computers.length === 0) {
          Scroll() {
            this.EmptyState()
          }
          .width('100%')
          .layoutWeight(1)
        } else {
          // V6.7 我的设备分区头（蓝色竖条 + 数量小胶囊 + 操作提示）
          Column({ space: 4 }) {
            Row({ space: 8 }) {
              Row()
                .width(3.5)
                .height(17)
                .borderRadius(2)
                .linearGradient({
                  angle: 180,
                  colors: [['#5B88F8', 0.0], ['#3261E7', 1.0]]
                })
              Text('我的设备')
                .fontSize(20)
                .fontWeight(FontWeight.Bold)
                .fontColor(this.cText())
              Text(`${this.viewModel.computerCount}`)
                .fontSize(11.5)
                .fontWeight(FontWeight.Bold)
                .fontColor(this.cBlue())
                .padding({ left: 8, right: 8, top: 2, bottom: 2 })
                .borderRadius(99)
                .backgroundColor(this.cTint())
              Blank()
              Text(`${this.viewModel.onlineCount} / ${this.viewModel.computerCount} 在线`)
                .fontSize(11.5)
                .fontWeight(FontWeight.Medium)
                .fontColor(this.cSub())
                .padding({ left: 8, right: 8, top: 3, bottom: 3 })
                .borderRadius(99)
                .backgroundColor(this.cSoft())
            }
            .width('100%')
            .alignItems(VerticalAlign.Center)

            Text('点卡片或右侧播放开始远控 · 长按可改名、传文件')
              .fontSize(11.5)
              .fontColor(this.cMute())
              .width('100%')
          }
          .width('100%')
          .padding({ left: 19, right: 19, top: 4, bottom: 10 })

          this.ComputerList()
        }

        // 底部操作栏 (有电脑时显示，空状态由 EmptyState 自带按钮)
        if (!this.isInitializing && this.viewModel.computers.length > 0) {
          this.BottomBar()
        }
      }
      .width('100%')
      .height('100%')
      .defaultFocus(true)

      // PIN 对话框
      if (this.showPinDialog) {
        PinDialogView({
          pin: this.currentPin,
          computerName: this.pairingComputerName,
          onClose: () => { this.showPinDialog = false; }
        })
      }

      // 关于对话框
      if (this.showAboutDialog) {
        AboutDialogView({
          onClose: () => { this.showAboutDialog = false; }
        })
      }

      // 修改设备备注对话框
      if (this.showRemarkDialog) {
        this.RemarkDialogOverlay()
      }

      // 锁屏自动解锁配置对话框
      if (this.showAutoUnlockDialog) {
        this.AutoUnlockDialogOverlay()
      }
    }
    .width('100%')
    .height('100%')
    .backgroundColor(this.cBg())
    .onAreaChange((oldValue: Area, newValue: Area) => {
      // 检测屏幕尺寸变化（旋转屏幕时）
      const width = newValue.width as number;
      const height = newValue.height as number;
      this.screenWidth = width;
      this.isLandscape = width > height;
    })
    }
    .hideTitleBar(true)
    .onShown(() => this.onPageShow())
    .onHidden(() => this.onPageHide())
    .onBackPressed(() => {
      if (this.showPinDialog) {
        this.showPinDialog = false;
        return true;
      }
      if (this.showRemarkDialog) {
        this.showRemarkDialog = false;
        return true;
      }
      if (this.showAutoUnlockDialog) {
        this.showAutoUnlockDialog = false;
        return true;
      }
      if (this.showAboutDialog) {
        this.showAboutDialog = false;
        return true;
      }
      // 根页面：返回键退到后台（router 时代首页按返回的系统默认行为，进程保活可秒恢复）
      if (AppNav.stack.size() <= 1) {
        this.moveSelfToBackground();
        return true;
      }
      return false;
    })
  }

  @Builder
  LoadingState() {
    Column() {
      LoadingProgress()
        .width(44)
        .height(44)
        .color('#3261E7')
      Text('正在加载...')
        .fontSize(14)
        .fontColor(this.cSub())
        .margin({ top: 14 })
    }
    .width('100%')
    .height('100%')
    .justifyContent(FlexAlign.Center)
  }

  @Builder
  EmptyState() {
    Column() {
      Column() {
        if (this.isDarkMode) {
          Row()
            .width('100%')
            .height(1)
            .backgroundColor('#1FFFFFFF')
        }
        Column() {
          // 3D 雾面玻璃显示器插画
          GlassMonitorArt()
            .margin({ bottom: AppSpacing.Large })

          Text('还没有保存的设备')
            .fontSize(20)
            .fontWeight(FontWeight.Bold)
            .fontColor(this.cText())
            .margin({ bottom: 8 })

          Text('搜索同一局域网内运行 PiuLink 的电脑，或在上方输入对方远控码直接连接')
            .fontSize(13.5)
            .lineHeight(20)
            .fontColor(this.cSub())
            .textAlign(TextAlign.Center)
            .padding({ left: AppSpacing.Medium, right: AppSpacing.Medium })

          // 主按钮：搜索附近电脑
          Button({ type: ButtonType.Normal }) {
            Row({ space: 8 }) {
              if (this.isScanning) {
                LoadingProgress()
                  .width(18)
                  .height(18)
                  .color('#FFFFFF')
              } else {
                Image($r('app.media.ic_refresh'))
                  .width(18)
                  .height(18)
                  .fillColor('#FFFFFF')
              }
              Text(this.isScanning ? '正在搜索附近电脑...' : '搜索附近电脑')
                .fontSize(14.5)
                .fontWeight(FontWeight.Medium)
                .fontColor('#FFFFFF')
            }
            .justifyContent(FlexAlign.Center)
          }
          .width('100%')
          .height(44)
          .borderRadius(12)
          .linearGradient({
            angle: 135,
            colors: [['#4473F2', 0.0], ['#3261E7', 1.0]]
          })
          .shadow({
            radius: 10,
            color: this.isDarkMode ? '#4A1B45B5' : '#2E3261E7',
            offsetX: 0,
            offsetY: 4
          })
          .margin({ top: AppSpacing.XLarge })
          .enabled(!this.isScanning)
          .onClick(() => {
            if (!this.isScanning) {
              this.refreshKnownHosts();
            }
          })

          // 次操作按钮：扫码连接 + 输入邀请/IP
          Row({ space: 10 }) {
            Button({ type: ButtonType.Normal }) {
              Row({ space: 6 }) {
                Image($r('app.media.ic_scan'))
                  .width(16)
                  .height(16)
                  .fillColor(this.cBlue())
                Text('扫码连接')
                  .fontSize(13.5)
                  .fontWeight(FontWeight.Medium)
                  .fontColor(this.cBlue())
              }
            }
            .layoutWeight(1)
            .height(40)
            .borderRadius(11)
            .backgroundColor(this.cTint())
            .onClick(() => this.scanAndImportKeys())

            Button({ type: ButtonType.Normal }) {
              Row({ space: 6 }) {
                Image($r('app.media.ic_add'))
                  .width(16)
                  .height(16)
                  .fillColor(this.cText())
                Text('输入邀请/IP')
                  .fontSize(13.5)
                  .fontWeight(FontWeight.Medium)
                  .fontColor(this.cText())
              }
            }
            .layoutWeight(1)
            .height(40)
            .borderRadius(11)
            .backgroundColor(this.cSoft())
            .border({ width: 1, color: this.cLine() })
            .onClick(() => AppNav.push('AddPcPageV2'))
          }
          .width('100%')
          .margin({ top: 10 })

          // 底部轻量化文字链入口：从备份文件恢复设置
          Text('从备份文件恢复设置')
            .fontSize(12.5)
            .fontColor(this.cMute())
            .margin({ top: 16 })
            .onClick(async () => {
              await SettingsBackupService.importFromFile();
            })
        }
        .width('100%')
        .padding({ left: 20, right: 20, top: 24, bottom: 22 })
        .alignItems(HorizontalAlign.Center)
      }
      .width('100%')
      .clip(true)
      .backgroundColor(this.cPaper())
      .borderRadius(18)
      .border({ width: 1, color: this.cLine() })
      .shadow(this.isDarkMode
        ? { radius: 16, color: '#55040812', offsetX: 0, offsetY: 6 }
        : { radius: 12, color: '#0C162C53', offsetX: 0, offsetY: 4 })
    }
    .width('100%')
    .padding({ left: 19, right: 19, top: 4, bottom: AppSpacing.Large })
    .justifyContent(FlexAlign.Center)
  }

  /**
   * 计算网格列数
   * 横屏或宽屏时使用多列布局
   */
  private getGridColumns(): number {
    if (this.screenWidth >= 900) return 3;  // 大屏幕 3 列
    if (this.screenWidth >= 600 || this.isLandscape) return 2;  // 中等屏幕或横屏 2 列
    return 1;  // 竖屏单列
  }

  @Builder
  ComputerList() {
    Refresh({ refreshing: $$this.isRefreshing }) {
      if (this.getGridColumns() > 1) {
        // 横屏/宽屏：使用 Grid 布局
        Grid() {
          ForEach(this.viewModel.computers, (computer: ObservableComputer, index: number) => {
            GridItem() {
              ComputerCard({
                computer: computer,
                displayRemark: this.getComputerRemark(computer.uuid, this.remarkVersion),
                preferSuperScreen: this.preferSuperScreen,
                onlineTransitionVersion: computer.onlineTransitionVersion,
                onTap: () => {
                  if (!computer.isOnline) {
                    this.showComputerMenu(computer);
                  } else {
                    this.ensureActions().handleComputerTap(computer);
                  }
                },
                onLongPress: () => this.showComputerMenu(computer),
                onQuickStream: () => this.ensureActions().handleQuickStream(computer)
              })
            }
          }, (computer: ObservableComputer) => `${computer.uuid}:${this.remarkVersion}`)
        }
        .columnsTemplate(this.getGridColumns() === 3 ? '1fr 1fr 1fr' : '1fr 1fr')
        .columnsGap(AppSpacing.Medium)
        .rowsGap(AppSpacing.Medium)
        .width('100%')
        .padding({ left: AppSpacing.Large, right: AppSpacing.Large })
        .scrollBar(BarState.Off)
        .edgeEffect(EdgeEffect.Spring)
      } else {
        // 竖屏：使用 List 布局
        List({ space: AppSpacing.Medium }) {
          LazyForEach(this.computerDataSource, (computer: ObservableComputer, index: number) => {
            ListItem() {
              ComputerCard({
                computer: computer,
                displayRemark: this.getComputerRemark(computer.uuid, this.remarkVersion),
                preferSuperScreen: this.preferSuperScreen,
                onlineTransitionVersion: computer.onlineTransitionVersion,
                onTap: () => {
                  if (!computer.isOnline) {
                    this.showComputerMenu(computer);
                  } else {
                    this.ensureActions().handleComputerTap(computer);
                  }
                },
                onLongPress: () => this.showComputerMenu(computer),
                onQuickStream: () => this.ensureActions().handleQuickStream(computer)
              })
            }
          }, (computer: ObservableComputer) => `${computer.uuid}:${this.remarkVersion}`)
        }
        .width('100%')
        .padding({ left: AppSpacing.Large, right: AppSpacing.Large })
        .scrollBar(BarState.Off)
        .edgeEffect(EdgeEffect.Spring)
        .cachedCount(5)
      }
    }
    .layoutWeight(1)
    .onRefreshing(() => {
      this.refreshComputers();
    })
  }

  @SuppressWarnings({ rules: [SuppressWarningsType.COMPATIBILITY] })
  @Builder
  BottomBar() {
    Row({ space: 10 }) {
      // 刷新按钮 - 重新轮询已知主机状态
      Button({ type: ButtonType.Normal }) {
        if (this.isScanning) {
          LoadingProgress()
            .width(20)
            .height(20)
            .color(this.cSub())
        } else {
          Image($r('app.media.ic_refresh'))
            .width(20)
            .height(20)
            .fillColor(this.cSub())
        }
      }
      .width(46)
      .height(46)
      .borderRadius(13)
      .backgroundColor(this.cSoft())
      .border({ width: 1, color: this.cLine() })
      .enabled(!this.isScanning)
      .onClick(() => this.refreshKnownHosts())

      // 主操作按钮 - V6.6 .mbottom primary button
      Button({ type: ButtonType.Normal }) {
        Row({ space: 8 }) {
          Image($r('app.media.ic_add'))
            .width(20)
            .height(20)
            .fillColor('#FFFFFF')
          Text('新建连接')
            .fontSize(15)
            .fontWeight(FontWeight.Medium)
            .fontColor('#FFFFFF')
        }
        .justifyContent(FlexAlign.Center)
      }
      .layoutWeight(1)
      .height(46)
      .borderRadius(13)
      .linearGradient({
        angle: 135,
        colors: [['#4473F2', 0.0], ['#3261E7', 1.0]]
      })
      .shadow({
        radius: 10,
        color: this.isDarkMode ? '#4A1B45B5' : '#2B3261E7',
        offsetX: 0,
        offsetY: 3
      })
      .onClick(() => AppNav.push('AddPcPageV2'))

      // 下载壁纸到相册 - 使用 SaveButton 安全控件
      // 注意：SaveButton 作为安全控件，背景色透明度有最低限制 (α >= 0x1A)
      if (this.backgroundImageUrl.length > 0) {
        SaveButton({
          icon: SaveIconStyle.FULL_FILLED,
          buttonType: ButtonType.Normal
        })
          .width(46)
          .height(46)
          .borderRadius(13)
          .iconSize(20)
          .iconColor(this.cSub())
          .backgroundColor(this.isDarkMode ? 0xFF222C3E : 0xFFF1F4F9)
          .onClick(this.handleSaveWallpaperClick)
      }
    }
    .width('100%')
    .alignItems(VerticalAlign.Center)
    .padding({
      left: 19,
      right: 19,
      top: 12,
      bottom: 14
    })
    .backgroundColor(this.cPaper())
    .border({ width: { top: 1 }, color: this.cLine() })
  }

  // 刷新壁纸（获取新的随机图片）- 由摇一摇触发
  private async refreshWallpaper(): Promise<void> {
    try {
      ToastQueue.show({ message: '正在刷新壁纸...' });
      await this.loadBackgroundImage(true);
      if (this.backgroundImageUrl) {
        ToastQueue.show({ message: '壁纸已刷新' });
      } else {
        ToastQueue.show({ message: '刷新失败' });
      }
    } catch (err) {
      ToastQueue.show({ message: '刷新壁纸失败' });
    }
  }

  /**
   * SaveButton 保存壁纸点击回调
   * 使用安全控件授权后保存图片到相册
   */
  @SuppressWarnings({ rules: [SuppressWarningsType.SYSCAP] })
  handleSaveWallpaperClick: SaveButtonCallback = async (
    event: ClickEvent,
    result: SaveButtonOnClickResult,
    error?: BusinessError
  ) => {
    if (result === SaveButtonOnClickResult.SUCCESS) {
      const context = this.getUIContext().getHostContext() as common.UIAbilityContext;
      await this.backgroundUtil.saveImageToGallery(this.backgroundImageUrl, context);
    } else if (result === SaveButtonOnClickResult.TEMPORARY_AUTHORIZATION_FAILED) {
      Logger.error('PcListPageV2', '保存授权失败', error);
      ToastQueue.show({ message: '保存授权失败' });
    }
  };

  // ==================== 业务逻辑 ====================

  private async refreshComputers(): Promise<void> {
    this.isRefreshing = true;
    try {
      await this.computerManager.refreshAllComputers();
      this.syncViewModelFromManager();
    } catch (err) {
      Logger.error('PcListPageV2', '刷新失败', err);
    } finally {
      this.isRefreshing = false;
    }
  }

  /** 扫码：自动识别 PiuLink 邀请、演示链接、旧配对 URL 或按键配置 */
  private async scanAndImportKeys(): Promise<void> {
    if (!QrShareService.isScanQrCodeSupported()) {
      this.canScanQrCode = false;
      ToastQueue.show({
        message: QrShareService.getScanUnsupportedMessage() + '，已为你打开新连接页面',
        duration: 2000
      });
      AppNav.push('AddPcPageV2');
      return;
    }

    const result = await QrShareService.scanQrCode();
    if (!result) {
      ToastQueue.show({ message: '扫码取消或失败', duration: 1500 });
      return;
    }

    const trimmed = result.trim();
    Logger.info('PcListPageV2', `[Scan] 扫码结果 (${trimmed.length}字符): ${trimmed.substring(0, 100)}`);

    // 优先识别 PiuLink 邀请链接或远程演示链接 -> 跳转 AddPcPageV2 预填
    if (InviteService.parseInvite(trimmed) || DeviceAccess.parseInvite(trimmed) || DeviceAccess.isPresentationLink(trimmed)) {
      AppNav.push('AddPcPageV2', { initialInput: trimmed } as AddPcPageParams);
      return;
    }

    // 检测 moonlight://pair URL（旧版 Sunshine 4 位 PIN QR 配对，已停用，弹窗引导改用设备授权）
    if (trimmed.startsWith('moonlight://pair')) {
      this.handleQrPairing(trimmed);
      return;
    }

    const parsed = await QrShareService.deserialize(trimmed);
    if (!parsed) {
      // 兜底：若为 IP/域名文本，也预填到新连接页面
      AppNav.push('AddPcPageV2', { initialInput: trimmed } as AddPcPageParams);
      return;
    }
    const name = parsed[0];
    const keys = parsed[1];
    this.optionPickerDialogConfig = {
      title: `导入配置: ${name}`,
      subtitle: `包含 ${keys.length} 个按键`,
      options: [
        { title: '替换导入', value: 'replace' } as OptionItem,
        { title: '合并导入', value: 'merge' } as OptionItem,
      ],
      selectedValue: '',
      onSelect: async (option: OptionItem) => {
        if (option.value === 'replace') {
          await CustomKeyStore.saveKeys(keys);
          ToastQueue.show({ message: `已导入 "${name}" (${keys.length} 个按键)`, duration: 2000 });
        } else {
          const existing = await CustomKeyStore.getKeys();
          await CustomKeyStore.saveKeys(existing.concat(keys));
          ToastQueue.show({ message: `已合并 ${keys.length} 个按键`, duration: 2000 });
        }
      }
    };
    this.optionPickerDialogController = new CustomDialogController({
      builder: OptionPickerDialog({
        config: this.optionPickerDialogConfig
      }),
      alignment: DialogAlignment.Bottom,
      customStyle: true,
      backgroundColor: Color.Transparent
    });
    this.optionPickerDialogController.open();
  }

  /** 拦截旧版 Sunshine 4 位 PIN QR 配对 URL，引导改用 PiuLink 设备授权 */
  private handleQrPairing(url: string): void {
    // 解析 moonlight://pair?host=...&port=...&pin=...&name=...
    const queryStart = url.indexOf('?');
    const paramStr = queryStart >= 0 ? url.substring(queryStart + 1) : '';
    const params = new Map<string, string>();
    for (const part of paramStr.split('&')) {
      const eq = part.indexOf('=');
      if (eq > 0) {
        params.set(part.substring(0, eq), decodeURIComponent(part.substring(eq + 1)));
      }
    }

    const host = params.get('host') ?? '';
    const portStr = params.get('port') ?? '';
    const pin = params.get('pin') ?? '';
    const serverName = params.get('name') ?? host;

    if (!host || !pin) {
      ToastQueue.show({ message: '二维码缺少必要信息', duration: 2000 });
      return;
    }

    const address = portStr ? `${host}:${portStr}` : host;
    this.showConfirmDialog({
      title: '请改用设备授权连接',
      message: `${serverName}\n${address}\n\n旧版 4 位配对码方式已移除。请扫描电脑首页的 PiuLink 邀请二维码，或手动添加主机后通过密码/主机确认授权。`,
      confirmButton: { text: '知道了', onClick: () => {} }
    });
  }

  /**
   * 手动刷新：重新轮询所有已知主机的在线状态，并重启后台 mDNS 发现。
   * 不直接调 mdnsDiscovery.discover()，避免把持续扫描杀掉且不恢复。
   */
  private async refreshKnownHosts(): Promise<void> {
    if (this.isScanning) {
      return;
    }

    this.isScanning = true;
    try {
      this.computerManager.restartBackgroundScan();
      await this.computerManager.refreshAllComputers();
      this.syncViewModelFromManager();
      ToastQueue.show({ message: '刷新完成' });
    } catch (err) {
      Logger.error('PcListPageV2', '刷新失败', err);
      ToastQueue.show({ message: '刷新失败' });
    } finally {
      this.isScanning = false;
    }
  }

  private showComputerMenu(computer: ObservableComputer): void {
    const actions = this.ensureActions();
    const callbacks: ComputerMenuCallbacks = {
      onConnectDesktop: (c) => actions.handleQuickStream(c),
      onResumeGame: (c) => actions.resumeGame(c),
      onQuitGame: (c) => actions.quitGame(c),
      onSwitchDisplay: (c) => { this.handleSwitchDisplay(c); },
      onAppList: (c) => { actions.showQuickAppLauncher(c); },
      onPairFileTransfer: (c) => { this.openTransferPage(c); },
      onAutoUnlockConfig: (c) => { this.openAutoUnlockDialog(c); },
      onEditRemark: (c) => { this.openRemarkDialog(c); },
      onWake: (c) => actions.wakeComputer(c),
      onPair: (c) => actions.pairWithComputer(c),
      onUnpair: (c) => actions.unpairComputer(c),
      onDelete: (c) => actions.deleteComputer(c),
      onHostWebUi: (c) => AppNav.push('HostWebUiPage', { computerId: c.uuid } as HostWebUiPageParams),
      onSleep: (c) => actions.sleepComputer(c),
      onTestNetwork: (c) => actions.testNetwork(c),
      onShowDetails: (c) => actions.showComputerDetails(c)
    };

    const menuResult = ComputerMenuHelper.generateMenu(computer, callbacks);
    if (computer.isOnline && computer.isPaired) {
      let transferIdx = -1;
      for (let i = 0; i < menuResult.options.length; i++) {
        if (menuResult.options[i].title === '文件传输配对') {
          menuResult.options[i].title = '文件传输';
          menuResult.options[i].subtitle = '向主机发送文本、文件或管理传输配对';
          transferIdx = i;
          break;
        }
      }
      const terminalActionKey = 'action_terminal_ssh';
      menuResult.actionMap.set(terminalActionKey, () => {
        this.openTerminalPage(computer);
      });
      const terminalOption: OptionItem = {
        title: '远程终端 / SSH',
        subtitle: '查看主机 SSH 就绪状态并一键复制或连接',
        value: terminalActionKey
      };
      if (transferIdx >= 0) {
        menuResult.options.splice(transferIdx + 1, 0, terminalOption);
      } else {
        menuResult.options.push(terminalOption);
      }
    }
    const displayName = this.getComputerRemark(computer.uuid, this.remarkVersion) || computer.name;

    // 设置配置
    this.optionPickerDialogConfig = {
      title: displayName,
      subtitle: computer.statusText,
      options: menuResult.options,
      selectedValue: '',
      onSelect: (option: OptionItem) => {
        const action = menuResult.actionMap.get(option.value as string);
        if (action) {
          action();
        }
      }
    };

    // 创建并打开弹窗
    this.optionPickerDialogController = new CustomDialogController({
      builder: OptionPickerDialog({
        config: this.optionPickerDialogConfig
      }),
      alignment: DialogAlignment.Bottom,
      customStyle: true,
      backgroundColor: Color.Transparent
    });
    this.optionPickerDialogController.open();
  }

  /** 切换屏幕 / 超级屏 */
  private async handleSwitchDisplay(computer: ObservableComputer): Promise<void> {
    try {
      ToastQueue.show({ message: '正在读取主机显示器列表...', duration: 1200 });
      const info = computer.toComputerInfo();
      const host = parseAddressAndPort(selectBestAddress(info)).host;
      if (!host) {
        ToastQueue.show({ message: '未找到可用的主机地址', duration: 2000 });
        return;
      }
      const companionPort = info.companionPort || DEFAULT_COMPANION_PORT;
      const inventory = await HostCompanionService.listDisplays(host, companionPort, info.serverCert);
      const displays = inventory ? inventory.displays : [];
      if (displays.length === 0) {
        ToastQueue.show({ message: '主机未返回可用显示器', duration: 2000 });
        return;
      }

      const options: OptionItem[] = [];
      let selectedValue = '';
      for (const d of displays) {
        const badges: string[] = [];
        if (d.isVirtual) badges.push('超级屏');
        if (d.isPrimary) badges.push('主屏');
        if (d.isSelected) {
          badges.push('当前');
          selectedValue = d.deviceId;
        }
        const badgeText = badges.length > 0 ? ` [${badges.join(' · ')}]` : '';
        options.push({
          title: `${d.name || d.deviceId}${badgeText}`,
          subtitle: `${d.width}×${d.height} @ ${d.refreshRate || 60}Hz`,
          value: d.deviceId
        });
      }

      this.optionPickerDialogConfig = {
        title: '切换屏幕 / 超级屏',
        subtitle: this.getComputerRemark(computer.uuid, this.remarkVersion) || computer.name,
        options: options,
        selectedValue: selectedValue,
        onSelect: async (opt: OptionItem) => {
          const targetId = opt.value as string;
          const targetDisplay = displays.find((d: CompanionDisplayInfo) => d.deviceId === targetId);
          try {
            const payload: SelectDisplayPayload = {
              deviceId: targetId,
              exclusive: targetDisplay ? targetDisplay.isVirtual : false,
              requestId: StringUtil.generateUUID()
            };
            const res = await HostCompanionService.selectDisplay(
              host,
              companionPort,
              payload,
              info.serverCert
            );
            if (res.ok) {
              ToastQueue.show({ message: `已切换显示器: ${opt.title}`, duration: 2000 });
            } else {
              ToastQueue.show({ message: `切换屏幕失败: ${res.error || '主机拒绝'}`, duration: 2500 });
            }
          } catch (err) {
            ToastQueue.show({ message: `切换屏幕失败: ${(err as Error).message}`, duration: 2500 });
          }
        }
      };
      this.optionPickerDialogController = new CustomDialogController({
        builder: OptionPickerDialog({
          config: this.optionPickerDialogConfig
        }),
        alignment: DialogAlignment.Bottom,
        customStyle: true,
        backgroundColor: Color.Transparent
      });
      this.optionPickerDialogController.open();
    } catch (err) {
      ToastQueue.show({ message: `读取显示器失败: ${(err as Error).message}`, duration: 2500 });
    }
  }

  /** 打开文件传输页面 */
  private openTransferPage(computer: ObservableComputer): void {
    const info = computer.toComputerInfo();
    const host = parseAddressAndPort(selectBestAddress(info)).host;
    if (!host) {
      ToastQueue.show({ message: '未找到可用的主机地址', duration: 2000 });
      return;
    }
    const displayName = this.getComputerRemark(computer.uuid, this.remarkVersion) || computer.name;
    const params: TransferPageParams = {
      computerUuid: info.uuid,
      computerName: displayName,
      host: host,
      companionPort: info.companionPort || DEFAULT_COMPANION_PORT,
      serverCert: info.serverCert
    };
    AppNav.push('TransferPage', params);
  }

  /** 打开远程终端 / SSH 页面 */
  private openTerminalPage(computer: ObservableComputer): void {
    const info = computer.toComputerInfo();
    const host = parseAddressAndPort(selectBestAddress(info)).host;
    if (!host) {
      ToastQueue.show({ message: '未找到可用的主机地址', duration: 2000 });
      return;
    }
    const displayName = this.getComputerRemark(computer.uuid, this.remarkVersion) || computer.name;
    const params: TerminalPageParams = {
      computerUuid: info.uuid,
      computerName: displayName,
      host: host,
      companionPort: info.companionPort || DEFAULT_COMPANION_PORT,
      serverCert: info.serverCert
    };
    AppNav.push('TerminalPage', params);
  }

  /** 打开修改设备备注弹窗 */
  private openRemarkDialog(computer: ObservableComputer): void {
    this.remarkTargetUuid = computer.uuid;
    this.remarkTargetName = computer.name;
    this.remarkInput = this.remarkMap.get(computer.uuid) || '';
    this.showRemarkDialog = true;
  }

  private async saveRemark(): Promise<void> {
    const trimmed = this.remarkInput.trim();
    try {
      await PreferencesUtil.put(`piulink.remark.${this.remarkTargetUuid}`, trimmed);
      this.remarkMap.set(this.remarkTargetUuid, trimmed);
      this.remarkVersion++;
      this.showRemarkDialog = false;
      ToastQueue.show({ message: trimmed ? '设备备注已更新' : '已清除设备备注', duration: 1500 });
    } catch (_e) {
      ToastQueue.show({ message: '保存备注失败', duration: 1500 });
    }
  }

  /** 打开锁屏自动解锁配置弹窗 */
  private async openAutoUnlockDialog(computer: ObservableComputer): Promise<void> {
    this.autoUnlockTarget = computer;
    this.autoUnlockCredential = '';
    this.autoUnlockHasSaved = false;
    this.autoUnlockBusy = false;
    try {
      const context = UI.get().getHostContext() as common.UIAbilityContext;
      const readRes = await AutoUnlockService.readCredentialResult(context, computer.uuid);
      this.autoUnlockHasSaved = readRes.state === 'ok';
      if (readRes.state === 'decrypt_error') {
        ToastQueue.show({ message: '已保存的解锁凭据无法解密，请重新输入并保存', duration: 2400 });
      }
    } catch (_e) {
      // 读取失败则以空表单打开
    }
    this.showAutoUnlockDialog = true;
  }

  private async saveAutoUnlockCredential(): Promise<void> {
    if (!this.autoUnlockTarget || this.autoUnlockBusy) return;
    this.autoUnlockBusy = true;
    try {
      const context = UI.get().getHostContext() as common.UIAbilityContext;
      const cred = this.autoUnlockCredential;
      await AutoUnlockService.setCredential(context, this.autoUnlockTarget.uuid, cred);
      this.autoUnlockHasSaved = cred.length > 0;
      ToastQueue.show({
        message: cred.length > 0 ? '锁屏自动解锁凭据已保存' : '已清除锁屏自动解锁凭据',
        duration: 1800
      });
      this.showAutoUnlockDialog = false;
    } catch (err) {
      ToastQueue.show({ message: `保存凭据失败: ${(err as Error).message}`, duration: 2500 });
    } finally {
      this.autoUnlockBusy = false;
    }
  }

  private async triggerAutoUnlockNow(): Promise<void> {
    if (!this.autoUnlockTarget || this.autoUnlockBusy) return;
    this.autoUnlockBusy = true;
    try {
      const context = UI.get().getHostContext() as common.UIAbilityContext;
      let cred = this.autoUnlockCredential;
      if (cred.length > 0) {
        await AutoUnlockService.setCredential(context, this.autoUnlockTarget.uuid, cred);
        this.autoUnlockHasSaved = true;
      } else {
        cred = await AutoUnlockService.getCredential(context, this.autoUnlockTarget.uuid);
      }
      const info = this.autoUnlockTarget.toComputerInfo();
      const host = parseAddressAndPort(selectBestAddress(info)).host;
      const httpsPort = info.httpsPort || 48984;
      const res = await AutoUnlockService.triggerAutoUnlock(
        host,
        httpsPort,
        info.companionPort || DEFAULT_COMPANION_PORT,
        cred,
        info.serverCert
      );
      ToastQueue.show({ message: res.message, duration: 2200 });
      if (res.ok) {
        this.showAutoUnlockDialog = false;
      }
    } catch (err) {
      ToastQueue.show({ message: `自动解锁失败: ${(err as Error).message}`, duration: 2500 });
    } finally {
      this.autoUnlockBusy = false;
    }
  }

  @Builder
  RemarkDialogOverlay() {
    Stack({ alignContent: Alignment.Center }) {
      Column()
        .width('100%')
        .height('100%')
        .backgroundColor(this.cVeil())
        .onClick(() => {
          this.showRemarkDialog = false;
        })

      Column({ space: 14 }) {
        Text('修改设备备注')
          .fontSize(18)
          .fontWeight(FontWeight.Bold)
          .fontColor(this.cText())
          .width('100%')

        Text(`原主机名：${this.remarkTargetName}（留空则恢复默认名称）`)
          .fontSize(12.5)
          .fontColor(this.cSub())
          .width('100%')

        TextInput({ placeholder: '输入自定义备注名称', text: this.remarkInput })
          .maxLength(40)
          .height(44)
          .backgroundColor(this.cSoft())
          .borderRadius(10)
          .border({ width: 1, color: this.cLine() })
          .fontColor(this.cText())
          .placeholderColor(this.cMute())
          .onChange((value: string) => {
            this.remarkInput = value;
          })
          .onSubmit(() => {
            this.saveRemark();
          })

        Row({ space: 10 }) {
          Button('取消')
            .layoutWeight(1)
            .height(42)
            .borderRadius(10)
            .backgroundColor(this.cSoft())
            .fontColor(this.cSub())
            .onClick(() => {
              this.showRemarkDialog = false;
            })

          Button('保存')
            .layoutWeight(1)
            .height(42)
            .borderRadius(10)
            .backgroundColor('#3261E7')
            .fontColor('#FFFFFF')
            .onClick(() => {
              this.saveRemark();
            })
        }
        .width('100%')
      }
      .width('86%')
      .constraintSize({ maxWidth: 420 })
      .padding(22)
      .borderRadius(21)
      .backgroundColor(this.cPaper())
      .border({ width: 1, color: this.cLine() })
    }
    .width('100%')
    .height('100%')
  }

  @Builder
  AutoUnlockDialogOverlay() {
    Stack({ alignContent: Alignment.Center }) {
      Column()
        .width('100%')
        .height('100%')
        .backgroundColor(this.cVeil())
        .onClick(() => {
          if (!this.autoUnlockBusy) {
            this.showAutoUnlockDialog = false;
          }
        })

      Column({ space: 12 }) {
        Text('锁屏自动解锁配置')
          .fontSize(18)
          .fontWeight(FontWeight.Bold)
          .fontColor(this.cText())
          .width('100%')

        Text(this.autoUnlockTarget
          ? `目标电脑：${this.getComputerRemark(this.autoUnlockTarget.uuid, this.remarkVersion) || this.autoUnlockTarget.name}`
          : '')
          .fontSize(12.5)
          .fontColor(this.cSub())
          .width('100%')

        TextInput({
          placeholder: this.autoUnlockHasSaved ? '已保存凭据（留空点击清除，或输入新凭据覆盖）' : '锁屏 PIN / 密码',
          text: this.autoUnlockCredential
        })
          .type(InputType.Password)
          .showPasswordIcon(true)
          .maxLength(128)
          .height(44)
          .backgroundColor(this.cSoft())
          .borderRadius(10)
          .border({ width: 1, color: this.cLine() })
          .fontColor(this.cText())
          .placeholderColor(this.cMute())
          .onChange((value: string) => {
            this.autoUnlockCredential = value;
          })

        Button('立即解锁')
          .width('100%')
          .height(42)
          .borderRadius(10)
          .backgroundColor(this.cTint())
          .fontColor(this.cBlue())
          .enabled(!this.autoUnlockBusy && (this.autoUnlockHasSaved || this.autoUnlockCredential.length > 0))
          .onClick(() => {
            this.triggerAutoUnlockNow();
          })

        Row({ space: 10 }) {
          Button('取消')
            .layoutWeight(1)
            .height(42)
            .borderRadius(10)
            .backgroundColor(this.cSoft())
            .fontColor(this.cSub())
            .enabled(!this.autoUnlockBusy)
            .onClick(() => {
              this.showAutoUnlockDialog = false;
            })

          Button(this.autoUnlockCredential.length > 0 ? '保存凭据' : '清除凭据')
            .layoutWeight(1)
            .height(42)
            .borderRadius(10)
            .backgroundColor('#3261E7')
            .fontColor('#FFFFFF')
            .enabled(!this.autoUnlockBusy)
            .onClick(() => {
              this.saveAutoUnlockCredential();
            })
        }
        .width('100%')
      }
      .width('88%')
      .constraintSize({ maxWidth: 420 })
      .padding(22)
      .borderRadius(21)
      .backgroundColor(this.cPaper())
      .border({ width: 1, color: this.cLine() })
    }
    .width('100%')
    .height('100%')
  }
}


@Builder
export function PcListPageV2Builder() {
  PcListPageV2()
}
