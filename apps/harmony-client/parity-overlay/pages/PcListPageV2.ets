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
import { ComputerInfo, PairState, selectBestAddress } from '../model/ComputerInfo';
import { ComputerManager } from '../service/ComputerManager';
import { ComputerCard } from '../components/ComputerCard';
import { ComputerListViewModel, ObservableComputer, ComputerDataSource } from '../viewmodel/ComputerViewModel';
import { AppColors, AppSizes, AppSpacing } from '../common/Theme';
import { common } from '@kit.AbilityKit';
import { display } from '@kit.ArkUI';
import { buffer } from '@kit.ArkTS';
import { BackgroundImageUtil, BackgroundImageType } from '../utils/BackgroundImageUtil';
import { BackgroundImage } from '../components/BackgroundImage';
import { sensor } from '@kit.SensorServiceKit';
import { OptionPickerDialog, OptionPickerDialogConfig, OptionItem } from '../components/dialogs/OptionPickerDialog';
import { ConfirmDialog, ConfirmDialogConfig, InfoDialog, InfoDialogConfig } from '../components/dialogs/ConfirmDialog';
import { BusinessError } from '@kit.BasicServicesKit';
import { ComputerMenuHelper, ComputerMenuCallbacks } from '../viewmodel/ComputerMenuHelper';
import { PcListActions, PcListUICallbacks } from '../viewmodel/PcListActions';
import { PairingManager, PairState as PMPairState } from '../service/network/PairingManager';
import { QrShareService } from '../service/network/QrShareService';
import { CustomKeyStore } from '../service/customkey/CustomKeyStore';
import { PcListTitleBar, TitleBarConfig } from '../components/PcListTitleBar';
import { GlassMonitorArt } from '../components/GlassMonitorArt';
import { PinDialogView, AboutDialogView } from '../components/dialogs/PcListDialogs';
import { SettingsBackupService } from '../service/SettingsBackupService';
import {
  HostCompanionService,
  DEFAULT_COMPANION_PORT,
  SelectDisplayPayload
} from '../service/HostCompanionService';
import { AutoUnlockService } from '../service/AutoUnlockService';
import { InviteService } from '../service/InviteService';
import { DeviceAccess } from '../service/DeviceAccess';
import { AddPcPageParams } from './AddPcPageV2';
import { TransferPageParams } from './TransferPage';
import { TerminalPageParams } from './TerminalPage';
import { parseAddressAndPort } from '../utils/NetHelper';
import { StringUtil } from '../utils/StringUtil';
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { ToastQueue } from '../utils/ToastQueue';
import { Logger } from '../common/Logger';
import { UI } from '../common/UI';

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

  aboutToAppear(): void {
    this.backgroundPageVisible = true;
    // 先设置 context 以便后续使用本地缓存（aboutToAppear 期间组件未挂载，走全局 UI 载体取 context）
    const context = UI.get().getHostContext() as common.UIAbilityContext;
    this.backgroundUtil.setContext(context);
    try {
      display.on('change', this.displayChangeListener);
    } catch (e) {
      Logger.warn('PcListPageV2', '屏幕方向监听不可用', e);
    }
    this.canScanQrCode = QrShareService.isScanQrCodeSupported();

    // 初始化业务逻辑处理类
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

    this.initializeAsync();
    this.loadBackgroundImage();
    this.startShakeDetection();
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

      // 首次使用检查免责声明
      const disclaimerAccepted = await this.backgroundUtil.isDisclaimerAccepted();
      if (generation !== this.backgroundLoadGeneration) return;
      if (!disclaimerAccepted) {
        // 显示免责声明弹窗
        this.showBackgroundDisclaimerDialog();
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

      // 首次安装检测：提示从备份恢复
      this.checkFirstLaunchRestore();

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

  build() {
    NavDestination() {
    Stack() {
      // 背景图层
      BackgroundImage({ imageUrl: this.backgroundImageUrl, imageOpacity: 0.7 })

      // 主内容
      Column() {
        // 标题栏
        PcListTitleBar({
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
        .width(48)
        .height(48)
        .color(AppColors.Primary)
      Text('正在加载...')
        .fontSize(AppSizes.FontBody)
        .fontColor(AppColors.TextSecondary)
        .margin({ top: AppSpacing.Large })
    }
    .width('100%')
    .height('100%')
    .justifyContent(FlexAlign.Center)
  }

  @Builder
  EmptyState() {
    Column() {
      // 3D 雾面玻璃显示器插画
      GlassMonitorArt()
        .margin({ bottom: AppSpacing.XLarge })

      Text('开始连接')
        .fontSize(AppSizes.FontTitle)
        .fontWeight(FontWeight.Bold)
        .fontColor(AppColors.TextPrimary)
        .margin({ bottom: AppSpacing.Small })

      Text('查找同一局域网内运行 PiuLink Host 的电脑')
        .fontSize(AppSizes.FontBody)
        .fontColor(AppColors.TextSecondary)
        .textAlign(TextAlign.Center)
        .padding({ left: AppSpacing.XXLarge, right: AppSpacing.XXLarge })

      Text('支持扫描 PiuLink 邀请二维码，或手动输入局域网 IP / 连接密码')
        .fontSize(AppSizes.FontCaption)
        .fontColor(AppColors.TextTertiary)
        .textAlign(TextAlign.Center)
        .margin({ top: AppSpacing.Small })
        .padding({ left: AppSpacing.Large, right: AppSpacing.Large })

      // 快速操作按钮
      Row() {
        Button({ type: ButtonType.Normal }) {
          Row() {
            Image($r('app.media.ic_refresh'))
              .width(20)
              .height(20)
              .fillColor(AppColors.TextOnPrimary)
              .margin({ right: 8 })
            Text('刷新')
              .fontSize(AppSizes.FontBody)
              .fontWeight(FontWeight.Medium)
              .fontColor(AppColors.TextOnPrimary)
          }
        }
        .height(46)
        .padding({ left: AppSpacing.XLarge, right: AppSpacing.XLarge })
        .borderRadius(AppSizes.RadiusLarge)
        .backgroundColor(AppColors.Primary)
        .enabled(!this.isScanning)
        .onClick(() => this.refreshKnownHosts())

        Button({ type: ButtonType.Normal }) {
          Row() {
            Image($r('app.media.ic_add'))
              .width(20)
              .height(20)
              .fillColor(AppColors.Primary)
              .margin({ right: 8 })
            Text('新连接')
              .fontSize(AppSizes.FontBody)
              .fontWeight(FontWeight.Medium)
              .fontColor(AppColors.Primary)
          }
        }
        .height(46)
        .padding({ left: AppSpacing.XLarge, right: AppSpacing.XLarge })
        .borderRadius(AppSizes.RadiusLarge)
        .backgroundColor(Color.Transparent)
        .borderWidth(1.5)
        .borderColor(AppColors.Primary)
        .margin({ left: AppSpacing.Medium })
        .onClick(() => AppNav.push('AddPcPageV2'))
      }
      .margin({ top: AppSpacing.XXLarge })
    }
    .width('100%')
    .padding({ top: AppSpacing.Large, bottom: AppSpacing.Large })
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
                    this.actions!.handleComputerTap(computer);
                  }
                },
                onLongPress: () => this.showComputerMenu(computer),
                onQuickStream: () => this.actions!.handleQuickStream(computer)
              })
            }
          }, (computer: ObservableComputer) => computer.uuid)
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
                    this.actions!.handleComputerTap(computer);
                  }
                },
                onLongPress: () => this.showComputerMenu(computer),
                onQuickStream: () => this.actions!.handleQuickStream(computer)
              })
            }
          }, (computer: ObservableComputer) => computer.uuid)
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
    Row() {
      // 刷新按钮 - 重新轮询已知主机状态
      Button({ type: ButtonType.Circle }) {
        if (this.isScanning) {
          LoadingProgress()
            .width(22)
            .height(22)
            .color(AppColors.TextSecondary)
        } else {
          Image($r('app.media.ic_refresh'))
            .width(22)
            .height(22)
            .fillColor(AppColors.TextSecondary)
        }
      }
      .width(44)
      .height(44)
      .backgroundColor(0x1A000000)  // 与 SaveButton 保持一致的半透明背景
      .enabled(!this.isScanning)
      .onClick(() => this.refreshKnownHosts())

      // 添加按钮 - 突出显示的中央大按钮
      Button({ type: ButtonType.Circle }) {
        Image($r('app.media.ic_add'))
          .width(28)
          .height(28)
          .fillColor(Color.White)
      }
      .width(56)
      .height(56)
      .backgroundColor(AppColors.Primary)
      .shadow({
        radius: 12,
        color: AppColors.PrimaryGlow,
        offsetX: 0,
        offsetY: 4
      })
      .margin({ left: AppSpacing.XLarge, right: AppSpacing.XLarge })
      .onClick(() => AppNav.push('AddPcPageV2'))

      // 下载壁纸到相册 - 使用 SaveButton 安全控件
      // 注意：SaveButton 作为安全控件，背景色透明度有最低限制 (α >= 0x1A)
      SaveButton({
        icon: SaveIconStyle.FULL_FILLED,
        buttonType: ButtonType.Circle
      })
        .width(44)
        .height(44)
        .iconSize(22)
        .iconColor(AppColors.TextSecondary)
        .backgroundColor(0x1A000000)  // 最低透明度的黑色背景
        .onClick(this.handleSaveWallpaperClick)
    }
    .width('100%')
    .justifyContent(FlexAlign.Center)
    .alignItems(VerticalAlign.Center)
    .padding({
      left: AppSpacing.Large,
      right: AppSpacing.Large,
      top: AppSpacing.Small,
      bottom: AppSpacing.Medium
    })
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

    // 检测 moonlight://pair URL（Sunshine QR 配对）
    if (trimmed.startsWith('moonlight://pair')) {
      await this.handleQrPairing(trimmed);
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

  /** 处理 Sunshine QR 配对 URL */
  private async handleQrPairing(url: string): Promise<void> {
    // 解析 moonlight://pair?host=...&port=...&pin=...&name=...
    const paramStr = url.substring(url.indexOf('?') + 1);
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
    if (address.length >= 0) {
      this.showConfirmDialog({
        title: '请改用设备授权连接',
        message: `${serverName}\n${address}\n\n旧版 4 位配对码方式已移除。请扫描电脑首页的 PiuLink 邀请二维码，或手动添加主机后通过密码/主机确认授权。`,
        confirmButton: { text: '知道了', onClick: () => {} }
      });
      return;
    }
    ToastQueue.show({ message: `正在连接 ${serverName}...`, duration: 2000 });

    try {
      // 1. 添加电脑
      const computer = await this.computerManager.addComputer(address);
      this.syncViewModelFromManager();

      if (computer.pairState === PairState.PAIRED) {
        ToastQueue.show({ message: `${serverName} 已配对`, duration: 2000 });
        return;
      }

      // 2. 使用 QR 码中的 PIN 自动配对（服务端已 preset，无需用户输入）
      ToastQueue.show({ message: `正在与 ${serverName} 配对...`, duration: 2000 });
      const context = UI.get().getHostContext() as common.UIAbilityContext;
      const pairingManager = new PairingManager(
        selectBestAddress(computer), computer.uuid, context, computer.httpPort
      );
      const result = await pairingManager.pair(pin);

      if (result.state === PMPairState.PAIRED) {
        let serverCertBase64 = '';
        if (result.serverCert) {
          serverCertBase64 = buffer.from(result.serverCert).toString('base64');
        }
        await this.computerManager.updateComputer(computer.uuid, {
          pairState: PairState.PAIRED,
          serverCert: serverCertBase64,
          pairName: result.pairName || ''
        });
        this.syncViewModelFromManager();
        ToastQueue.show({ message: `已成功配对 ${serverName}！` });
        this.actions!.handleQuickStreamById(computer.uuid);
      } else if (result.state === PMPairState.PIN_WRONG) {
        ToastQueue.show({ message: '二维码已过期，请在 Sunshine 重新生成', duration: 3000 });
      } else if (result.state === PMPairState.ALREADY_IN_PROGRESS) {
        ToastQueue.show({ message: '另一个设备正在配对中', duration: 2000 });
      } else {
        ToastQueue.show({ message: `配对失败: ${result.state}`, duration: 2000 });
      }
    } catch (error) {
      ToastQueue.show({ message: `连接失败: ${(error as Error).message}`, duration: 3000 });
    }
  }

  /**
   * 手动刷新：重新轮询所有已知主机的在线状态（不发起 mDNS 发现）。
   * 局域网内的新主机由 startBackgroundScan 持续自动发现；
   * 这里若改调 mdnsDiscovery.discover() 会反过来 stopDiscovery() 把后台扫描杀掉
   * （见 MdnsDiscovery.discover 的实现），因此按钮只做状态刷新。
   */
  private async refreshKnownHosts(): Promise<void> {
    if (this.isScanning) {
      return;
    }

    this.isScanning = true;
    try {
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
    const callbacks: ComputerMenuCallbacks = {
      onConnectDesktop: (c) => this.actions!.handleQuickStream(c),
      onResumeGame: (c) => this.actions!.resumeGame(c),
      onQuitGame: (c) => this.actions!.quitGame(c),
      onSwitchDisplay: (c) => { this.handleSwitchDisplay(c); },
      onAppList: (c) => { this.actions!.showQuickAppLauncher(c); },
      onPairFileTransfer: (c) => { this.openTransferPage(c); },
      onAutoUnlockConfig: (c) => { this.openAutoUnlockDialog(c); },
      onEditRemark: (c) => { this.openRemarkDialog(c); },
      onWake: (c) => this.actions!.wakeComputer(c),
      onPair: (c) => this.actions!.pairWithComputer(c),
      onUnpair: (c) => this.actions!.unpairComputer(c),
      onDelete: (c) => this.actions!.deleteComputer(c),
      onHostWebUi: (c) => AppNav.push('HostWebUiPage', { computerId: c.uuid } as HostWebUiPageParams),
      onSleep: (c) => this.actions!.sleepComputer(c),
      onTestNetwork: (c) => this.actions!.testNetwork(c),
      onShowDetails: (c) => this.actions!.showComputerDetails(c)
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
          try {
            const payload: SelectDisplayPayload = {
              deviceId: targetId,
              exclusive: false,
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
    AppNav.stack.pushPathByName('TransferPage', params);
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
    AppNav.stack.pushPathByName('TerminalPage', params);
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
      this.autoUnlockHasSaved = await AutoUnlockService.hasCredential(context, computer.uuid);
      if (this.autoUnlockHasSaved) {
        this.autoUnlockCredential = await AutoUnlockService.getCredential(context, computer.uuid);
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
        .backgroundColor('#80000000')
        .onClick(() => {
          this.showRemarkDialog = false;
        })

      Column({ space: 14 }) {
        Text('修改设备备注')
          .fontSize(AppSizes.FontTitle)
          .fontWeight(FontWeight.Bold)
          .fontColor(AppColors.TextPrimary)
          .width('100%')

        Text(`原主机名：${this.remarkTargetName}（留空则恢复默认名称）`)
          .fontSize(AppSizes.FontCaption)
          .fontColor(AppColors.TextSecondary)
          .width('100%')

        TextInput({ placeholder: '输入自定义备注名称', text: this.remarkInput })
          .maxLength(40)
          .height(44)
          .backgroundColor(AppColors.Background)
          .borderRadius(AppSizes.RadiusLarge)
          .border({ width: 1, color: AppColors.CardBorder })
          .fontColor(AppColors.TextPrimary)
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
            .borderRadius(AppSizes.RadiusLarge)
            .backgroundColor(AppColors.Surface)
            .fontColor(AppColors.TextSecondary)
            .onClick(() => {
              this.showRemarkDialog = false;
            })

          Button('保存')
            .layoutWeight(1)
            .height(42)
            .borderRadius(AppSizes.RadiusLarge)
            .backgroundColor(AppColors.Primary)
            .fontColor(AppColors.TextOnPrimary)
            .onClick(() => {
              this.saveRemark();
            })
        }
        .width('100%')
      }
      .width('86%')
      .constraintSize({ maxWidth: 420 })
      .padding(AppSpacing.XLarge)
      .borderRadius(AppSizes.RadiusXLarge)
      .backgroundColor(AppColors.CardBackground)
      .border({ width: 1, color: AppColors.CardBorder })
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
        .backgroundColor('#80000000')
        .onClick(() => {
          if (!this.autoUnlockBusy) {
            this.showAutoUnlockDialog = false;
          }
        })

      Column({ space: 12 }) {
        Text('锁屏自动解锁配置')
          .fontSize(AppSizes.FontTitle)
          .fontWeight(FontWeight.Bold)
          .fontColor(AppColors.TextPrimary)
          .width('100%')

        Text(this.autoUnlockTarget
          ? `目标电脑：${this.getComputerRemark(this.autoUnlockTarget.uuid, this.remarkVersion) || this.autoUnlockTarget.name}`
          : '')
          .fontSize(AppSizes.FontCaption)
          .fontColor(AppColors.TextSecondary)
          .width('100%')

        TextInput({ placeholder: '锁屏 PIN / 密码（留空保存将清除凭据）', text: this.autoUnlockCredential })
          .type(InputType.Password)
          .maxLength(128)
          .height(44)
          .backgroundColor(AppColors.Background)
          .borderRadius(AppSizes.RadiusLarge)
          .border({ width: 1, color: AppColors.CardBorder })
          .fontColor(AppColors.TextPrimary)
          .onChange((value: string) => {
            this.autoUnlockCredential = value;
          })

        Button('立即解锁')
          .width('100%')
          .height(42)
          .borderRadius(AppSizes.RadiusLarge)
          .backgroundColor(AppColors.Surface)
          .fontColor(AppColors.Primary)
          .border({ width: 1, color: AppColors.Primary })
          .enabled(!this.autoUnlockBusy && (this.autoUnlockHasSaved || this.autoUnlockCredential.length > 0))
          .onClick(() => {
            this.triggerAutoUnlockNow();
          })

        Row({ space: 10 }) {
          Button('取消')
            .layoutWeight(1)
            .height(42)
            .borderRadius(AppSizes.RadiusLarge)
            .backgroundColor(AppColors.Surface)
            .fontColor(AppColors.TextSecondary)
            .enabled(!this.autoUnlockBusy)
            .onClick(() => {
              this.showAutoUnlockDialog = false;
            })

          Button(this.autoUnlockCredential.length > 0 ? '保存凭据' : '清除凭据')
            .layoutWeight(1)
            .height(42)
            .borderRadius(AppSizes.RadiusLarge)
            .backgroundColor(AppColors.Primary)
            .fontColor(AppColors.TextOnPrimary)
            .enabled(!this.autoUnlockBusy)
            .onClick(() => {
              this.saveAutoUnlockCredential();
            })
        }
        .width('100%')
      }
      .width('88%')
      .constraintSize({ maxWidth: 420 })
      .padding(AppSpacing.XLarge)
      .borderRadius(AppSizes.RadiusXLarge)
      .backgroundColor(AppColors.CardBackground)
      .border({ width: 1, color: AppColors.CardBorder })
    }
    .width('100%')
    .height('100%')
  }
}


@Builder
export function PcListPageV2Builder() {
  PcListPageV2()
}
