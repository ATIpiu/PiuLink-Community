/*
 * Moonlight for HarmonyOS
 * Copyright (C) 2024-2025 Moonlight/AlkaidLab
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 */

/**
 * 串流控制抽屉菜单（4 顶部快捷磁贴 + 4 标签页：屏幕 / 输入 / 连接 / 会话）
 * 对齐 Android Game.java 4-Tab 抽屉与 iOS 横屏息屏/超级屏控制布局
 */
import { display, promptAction } from '@kit.ArkUI';
import { deviceInfo } from '@kit.BasicServicesKit';
import { StreamViewModel, TouchMode } from '../../viewmodel/StreamViewModel';
import { VirtualKey, sendShortcutKeys } from '../../service/customkey/CustomKeyTypes';
import { CustomKeyStore } from '../../service/customkey/CustomKeyStore';
import { ShortcutManager, Shortcut } from '../ShortcutManager';
import { ActionDialog, ActionDialogConfig, ConfirmDialog, ConfirmDialogConfig } from './ConfirmDialog';
import { DisplayScaleOptions, DisplayScaleResult, SuperCmd } from '../../service/streaming/NvHttp';
import { OptionPickerDialog, OptionPickerDialogConfig, OptionItem } from './OptionPickerDialog';
import { TouchGesturesGuideDialog } from './TouchGesturesGuideDialog';
import {
  GyroAssistService,
  GYRO_ACTIVATION_ALWAYS,
  GYRO_ACTIVATION_LT,
  GYRO_ACTIVATION_RT,
  GYRO_SENSITIVITY_MIN,
  GYRO_SENSITIVITY_MAX
} from '../../service/input/GyroAssistService';
import { SettingsKeys } from '../../service/SettingsService';
import { PreferencesUtil } from '../../utils/PreferencesUtil';
import { DeviceSensorService } from '../../service/input/DeviceSensorService';
import { ToastQueue } from '../../utils/ToastQueue';
import { TOUCH_MODE_MENU_OPTIONS } from '../TouchModeMenuOptions';
import {
  StreamMenuColors,
  OV_FONT_XS, OV_FONT_SM, OV_FONT_MD, OV_FONT_LG, OV_FONT_XL,
  OV_CARD_RADIUS, OV_CARD_BLUR,
} from '../../common/OverlayConstants';
import { Logger } from '../../common/Logger';

/** 主机显示器列表项（由 StreamPage 从 HostCompanionService 映射传入） */
export interface StreamDisplayItem {
  id: string;
  label: string;
  detail: string;
  isPrimary: boolean;
  isVirtual: boolean;
  isCapturing: boolean;
}

/** 内置快捷组合键项 */
interface BuiltinShortcutItem {
  label: string;
  keys: number[];
}

/** 菜单回调接口 */
export interface GameMenuCallbacks {
  onDismiss: () => void;
  onDisconnect: () => void;
  onQuitGame: () => void;
  onTouchModeChanged: (mode: string) => void;
  onOpenShortcutEditor?: () => void;
  onEditShortcut?: (shortcut: Shortcut) => void;
  onDeleteShortcut?: (shortcut: Shortcut) => void;
  onSendSuperCmd?: (cmdId: string) => void;
  onForceUsbDriver?: () => void;
  onToggleKeyboard?: () => void;
  onToggleMouseEmulation?: () => void;
  onControllerOpacityChange?: (opacity: number) => void;
  onControllerScaleChange?: (scale: number) => void;
  onTouchPassthroughChange?: (enabled: boolean) => void;
  /** 切换按键反劫持，返回实际生效的状态（失败返回 false/原状态） */
  onToggleKeyInterceptor?: (enable: boolean) => boolean;
  onClose?: () => void;
  onUnlockOverlay?: () => void;
  onToggleWindowMode?: () => void;
  onToggleCustomKeys?: () => void;
  onEditCustomKeys?: () => void;
  onExportCustomKeys?: () => void;
  onImportCustomKeys?: () => void;
  onTogglePanZoom?: () => void;
  onResetPanZoom?: () => void;
  onSwitchCustomKeyProfile?: (name: string) => void;
  // ── 新增 4-Tab 对齐回调 ──
  onToggleHostScreenOff?: (off: boolean) => void;
  onToggleLockOnDisconnect?: (enabled: boolean) => void;
  onToggleSuperScreen?: (enter: boolean) => Promise<boolean>;
  onRefreshDisplays?: () => Promise<StreamDisplayItem[]>;
  onSwitchCaptureDisplay?: (outputId: string, label: string) => Promise<boolean>;
  onExtendVirtualDisplay?: () => Promise<boolean>;
  onCloseVirtualExtension?: () => Promise<boolean>;
  onTouchpadSensitivityChange?: (sensitivity: number) => void;
  onToggleLocalCursor?: (show: boolean) => void;
  onSyncClipboard?: () => Promise<void>;
  onToggleNetworkWarnings?: (enabled: boolean) => void;
  onToggleHdr?: () => void;
  onTriggerAutoUnlock?: () => Promise<void>;
  onToggleBackgroundTask?: (enabled: boolean) => void;
  onToggleAutoPip?: (enabled: boolean) => void;
  // ── V6.6 控制中心扩展回调（100% 真实功能） ──
  onToggleGameLook?: (enabled: boolean) => void;
  onToggleVirtualWasd?: (enabled: boolean) => void;
  onEditWasdLayout?: () => void;
  onOpenRightDockEditor?: () => void;
  onToggleBottomShortcutBar?: (visible: boolean) => void;
  // ── 悬浮按钮 / 方向 / 手柄布局 / 串流内文件传输 ──
  onToggleFloatingHandleAutoDim?: (enabled: boolean) => void;
  onToggleHideLeftFloatingBall?: (hidden: boolean) => void;
  onToggleHideRightQuickDock?: (hidden: boolean) => void;
  onChangeScreenOrientation?: (mode: 'auto' | 'landscape' | 'portrait') => void;
  onEditGamepadPosition?: () => void;
  onResetGamepadPosition?: () => void;
  onOpenInStreamTransfer?: () => void;
}

/** 动作项配置 */
interface ActionItem {
  text: string;
  subtitle: string;
  color?: string;
  backgroundColor?: string;
  onClick: () => void;
}

const TAB_SCREEN = 0;
const TAB_INPUT = 1;
const TAB_CONNECTION = 2;
const TAB_SESSION = 3;

const TAB_LABELS: string[] = ['屏幕', '输入', '连接', '会话'];

const BUILTIN_SHORTCUTS: BuiltinShortcutItem[] = [
  { label: 'Esc', keys: [VirtualKey.VK_ESCAPE] },
  { label: 'Ctrl+Alt+Del', keys: [VirtualKey.VK_CONTROL, VirtualKey.VK_MENU, VirtualKey.VK_DELETE] },
  { label: 'Win', keys: [VirtualKey.VK_LWIN] },
  { label: 'Alt+Tab', keys: [VirtualKey.VK_MENU, VirtualKey.VK_TAB] },
  { label: 'Win+D', keys: [VirtualKey.VK_LWIN, VirtualKey.VK_D] }
];

const ANIMATION_DURATION_IN = 200;
const ANIMATION_DURATION_OUT = 180;
const BITRATE_DEBOUNCE_MS = 500;

@CustomDialog
export struct GameMenuDialog {
  controller: CustomDialogController;
  viewModel: StreamViewModel = new StreamViewModel();
  callbacks: GameMenuCallbacks = {
    onDismiss: () => {},
    onDisconnect: () => {},
    onQuitGame: () => {},
    onTouchModeChanged: () => {}
  };
  superCmds: SuperCmd[] = [];
  isUsbDriverMode: boolean = false;
  hasUsbGamepad: boolean = false;
  isMouseEmulationActive: boolean = false;
  hasConnectedGamepad: boolean = false;
  isFullscreen: boolean = true;
  controllerOpacity: number = 0.75;
  controllerScale: number = 1.0;
  touchPassthrough: boolean = false;
  showCustomKeys: boolean = false;
  isPanZoomActive: boolean = false;
  /** 按键注入 API 是否可用（API 13+） */
  keyInterceptorAvailable: boolean = false;
  /** 反劫持拦截器的真实运行状态 */
  keyInterceptorEnabled: boolean = false;
  /** 新增初始状态（由 StreamPage 打开菜单时传入） */
  hostScreenOff: boolean = false;
  lockOnDisconnect: boolean = false;
  superScreenActive: boolean = false;
  initialDisplays: StreamDisplayItem[] = [];
  touchpadSensitivity: number = 1.5;
  networkWarningsEnabled: boolean = true;
  backgroundTaskEnabled: boolean = true;
  autoPipEnabled: boolean = false;
  hasAutoUnlockCredential: boolean = false;
  /** V6.6 悬浮控制中心：主机/应用标题与实时交互开关 */
  hostDisplayTitle: string = '';
  gameLookMode: boolean = false;
  showVirtualWasd: boolean = false;
  showBottomShortcutBar: boolean = false;
  floatingHandleAutoDim: boolean = true;
  hideLeftFloatingBall: boolean = false;
  hideRightQuickDock: boolean = false;
  screenOrientationMode: 'auto' | 'landscape' | 'portrait' = 'auto';

  // ── 抽屉布局 & 动画状态 ──
  @State private activeTab: number = TAB_SCREEN;
  @State private drawerOffsetX: number = 360;
  @State private isCompactLandscape: boolean = false;
  @State private drawerWidthVp: number = 340;
  @State private panelMarginVp: number = 12;
  private isClosing: boolean = false;

  // ── 屏幕 Tab 状态 ──
  @State private hostScreenOffLocal: boolean = false;
  @State private lockOnDisconnectLocal: boolean = false;
  @State private superScreenActiveLocal: boolean = false;
  @State private isTogglingSuperScreen: boolean = false;
  @State private hostDisplays: StreamDisplayItem[] = [];
  @State private isLoadingDisplays: boolean = false;
  @State private isSwitchingDisplay: boolean = false;
  @State private isPanZoomActiveLocal: boolean = false;
  @State private floatingHandleAutoDimLocal: boolean = true;
  @State private hideLeftFloatingBallLocal: boolean = false;
  @State private hideRightQuickDockLocal: boolean = false;
  @State private screenOrientationLocal: 'auto' | 'landscape' | 'portrait' = 'auto';
  @State private dpiScaleOptions: DisplayScaleOptions | null = null;
  @State private isLoadingDpi: boolean = false;
  @State private isApplyingDpi: boolean = false;
  private isOpeningDpi: boolean = false;
  private dpiMenuGeneration: number = 0;
  private isDpiMenuVisible: boolean = false;
  private dpiPickerDialogController: CustomDialogController | undefined = undefined;

  // ── 输入 Tab 状态 ──
  @State private currentTouchMode: string = TouchMode.TRACKPAD;
  @State private touchpadSensitivityLocal: number = 1.5;
  @State private showLocalCursorLocal: boolean = false;
  @State private gameLookModeLocal: boolean = false;
  @State private showVirtualWasdLocal: boolean = false;
  @State private showBottomShortcutBarLocal: boolean = false;
  @State private showCustomKeysLocal: boolean = false;
  @State private isSyncingClipboard: boolean = false;
  @State private shortcuts: Shortcut[] = [];
  @State private dragFromIndex: number = -1;
  @State private dragOverIndex: number = -1;
  @State private isEditMode: boolean = false;
  private shortcutManager = ShortcutManager.getInstance();
  @State private micActive: boolean = false;
  @State private micDetail: string = '';
  @State private isTogglingMic: boolean = false;
  private micTimer: number = -1;
  @State private customKeyProfileNames: string[] = [];
  @State private customKeyActiveProfile: string = '';
  @State private showControllerLocal: boolean = false;
  @State private controllerOpacityLocal: number = 0.75;
  @State private controllerScaleLocal: number = 1.0;
  @State private touchPassthroughLocal: boolean = false;
  @State private gyroEnabled: boolean = false;
  @State private gyroSensitivity: number = 1.0;
  @State private gyroInvertX: boolean = false;
  @State private gyroInvertY: boolean = false;
  @State private gyroActivationKey: number = GYRO_ACTIVATION_ALWAYS;
  private hasGyroscope: boolean = false;
  @State private keyInterceptorEnabledLocal: boolean = false;

  // ── 连接 Tab 状态 ──
  @State private showOverlayLocal: boolean = false;
  @State private networkWarningsLocal: boolean = true;
  @State private currentBitrate: number = 0;
  @State private bitrateSliderValue: number = 0;
  @State private isAdjustingBitrate: boolean = false;
  @State private abrEnabled: boolean = false;
  private isTogglingAbr: boolean = false;
  private isSyncingAbrToggle: boolean = false;
  private bitrateDebounceTimer: number = -1;
  @State private audioVibrationEnabled: boolean = false;
  @State private audioVibrationStrength: number = 60;
  @State private audioVibrationSceneMode: string = '游戏/电影';

  // ── 会话 Tab 状态 ──
  @State private isTriggeringUnlock: boolean = false;
  @State private backgroundTaskLocal: boolean = true;
  @State private autoPipLocal: boolean = false;

  // 弹窗控制器
  private touchModeDialogController: CustomDialogController | undefined = undefined;
  private usbDriverDialogController: CustomDialogController | undefined = undefined;

  @Styles cardStyle() {
    .backgroundColor('#CC181F2E')
    .backdropBlur(OV_CARD_BLUR)
    .borderRadius(16)
    .border({ width: 1, color: '#2C374B' })
  }

  aboutToAppear(): void {
    this.isDpiMenuVisible = true;
    this.dpiMenuGeneration++;
    this.isOpeningDpi = false;
    this.isApplyingDpi = false;
    this.dpiScaleOptions = null;

    this.hostScreenOffLocal = this.hostScreenOff;
    this.lockOnDisconnectLocal = this.lockOnDisconnect;
    this.superScreenActiveLocal = this.superScreenActive;
    this.hostDisplays = this.initialDisplays.slice();
    this.isPanZoomActiveLocal = this.isPanZoomActive;
    this.floatingHandleAutoDimLocal = this.floatingHandleAutoDim;
    this.hideLeftFloatingBallLocal = this.hideLeftFloatingBall;
    this.hideRightQuickDockLocal = this.hideRightQuickDock;
    this.screenOrientationLocal = this.screenOrientationMode;

    this.currentTouchMode = this.viewModel.touchMode as string;
    this.touchpadSensitivityLocal = this.touchpadSensitivity;
    this.showLocalCursorLocal = this.viewModel.showLocalCursor;
    this.gameLookModeLocal = this.gameLookMode;
    this.showVirtualWasdLocal = this.showVirtualWasd;
    this.showBottomShortcutBarLocal = this.showBottomShortcutBar;
    this.showCustomKeysLocal = this.showCustomKeys;
    this.showControllerLocal = this.viewModel.showController;
    this.controllerOpacityLocal = this.controllerOpacity;
    this.controllerScaleLocal = this.controllerScale;
    this.touchPassthroughLocal = this.touchPassthrough;
    this.keyInterceptorEnabledLocal = this.keyInterceptorEnabled;

    this.showOverlayLocal = this.viewModel.showOverlay;
    this.networkWarningsLocal = this.networkWarningsEnabled;
    this.currentBitrate = this.viewModel.getCurrentBitrate();
    this.bitrateSliderValue = this.bitrateToSliderValue(this.currentBitrate);
    this.abrEnabled = this.viewModel.isAbrEnabled();
    const streamConfig = this.viewModel.streamConfig;
    if (streamConfig) {
      this.audioVibrationEnabled = streamConfig.enableAudioVibration;
      this.audioVibrationStrength = Math.max(10, Math.min(100, streamConfig.audioVibrationStrength));
      this.audioVibrationSceneMode =
        streamConfig.audioVibrationSceneMode === '音乐/节奏' ? '音乐/节奏' : '游戏/电影';
    }

    this.backgroundTaskLocal = this.backgroundTaskEnabled;
    this.autoPipLocal = this.autoPipEnabled;

    this.shortcuts = this.shortcutManager.getShortcuts();
    this.loadGyroSettings();
    this.loadCustomKeyProfiles();
    this.refreshMic();
    if (this.micTimer !== -1) clearInterval(this.micTimer);
    this.micTimer = setInterval(() => this.refreshMic(), 500);
    this.detectLayoutMode();
    this.animateIn();

    // 自动拉取最新主机显示器列表
    if (this.callbacks.onRefreshDisplays) {
      this.refreshHostDisplays();
    }
  }

  aboutToDisappear(): void {
    if (this.micTimer !== -1) clearInterval(this.micTimer);
    this.micTimer = -1;
    this.isDpiMenuVisible = false;
    this.dpiMenuGeneration++;
    this.dpiPickerDialogController?.close();
    this.dpiPickerDialogController = undefined;
    if (this.bitrateDebounceTimer !== -1) {
      clearTimeout(this.bitrateDebounceTimer);
      this.bitrateDebounceTimer = -1;
    }
  }

  private detectLayoutMode(): void {
    try {
      const displayInfo = display.getDefaultDisplaySync();
      const vpWidth = displayInfo.width / displayInfo.densityPixels;
      const vpHeight = displayInfo.height / displayInfo.densityPixels;
      this.isCompactLandscape = vpWidth > vpHeight && vpHeight < 540;
      const isWideScreen = vpWidth >= 720;
      this.panelMarginVp = isWideScreen ? 16 : 12;
      if (vpWidth > vpHeight) {
        this.drawerWidthVp = Math.max(300, Math.min(360, Math.round(vpWidth * (isWideScreen ? 0.44 : 0.56))));
      } else {
        this.drawerWidthVp = Math.max(290, Math.min(360, Math.round(vpWidth - this.panelMarginVp * 2)));
      }
    } catch (_) {
      this.isCompactLandscape = false;
      this.panelMarginVp = 12;
      this.drawerWidthVp = 340;
    }
  }

  private animateIn(): void {
    this.drawerOffsetX = this.drawerWidthVp;
    this.getUIContext().animateTo({
      duration: ANIMATION_DURATION_IN,
      curve: Curve.FastOutSlowIn
    }, () => {
      this.drawerOffsetX = 0;
    });
  }

  private animateOut(): void {
    if (this.isClosing) return;
    this.isClosing = true;
    const callbacks = this.callbacks;
    this.getUIContext().animateTo({
      duration: ANIMATION_DURATION_OUT,
      curve: Curve.FastOutLinearIn
    }, () => {
      this.drawerOffsetX = this.drawerWidthVp + 24;
    });
    setTimeout(() => {
      callbacks.onClose?.();
      callbacks.onDismiss();
    }, ANIMATION_DURATION_OUT + 30);
  }

  private refreshMic(): void {
    const session = this.viewModel.getSession();
    this.micActive = session?.isMicrophoneActive() ?? false;
    this.micDetail = session?.microphoneDetail() || '';
  }

  private async refreshHostDisplays(): Promise<void> {
    if (!this.callbacks.onRefreshDisplays || this.isLoadingDisplays) return;
    this.isLoadingDisplays = true;
    try {
      const items = await this.callbacks.onRefreshDisplays();
      this.hostDisplays = items;
    } catch (err) {
      Logger.warn('GameMenuDialog', `刷新主机屏幕失败: ${(err as Error).message}`);
    } finally {
      this.isLoadingDisplays = false;
    }
  }

  private handleQuickSwitchDisplay(): void {
    if (this.hostDisplays.length >= 2 && this.callbacks.onSwitchCaptureDisplay) {
      const currentIdx = this.hostDisplays.findIndex((item: StreamDisplayItem) => item.isCapturing);
      const nextIdx = currentIdx >= 0 ? (currentIdx + 1) % this.hostDisplays.length : 0;
      const target = this.hostDisplays[nextIdx];
      this.switchToDisplay(target);
      return;
    }
    this.activeTab = TAB_SCREEN;
    this.refreshHostDisplays();
  }

  private async switchToDisplay(item: StreamDisplayItem): Promise<void> {
    if (!this.callbacks.onSwitchCaptureDisplay || this.isSwitchingDisplay) return;
    this.isSwitchingDisplay = true;
    try {
      const ok = await this.callbacks.onSwitchCaptureDisplay(item.id, item.label);
      if (ok) {
        this.hostDisplays = this.hostDisplays.map((d: StreamDisplayItem): StreamDisplayItem => ({
          id: d.id,
          label: d.label,
          detail: d.detail,
          isPrimary: d.isPrimary,
          isVirtual: d.isVirtual,
          isCapturing: d.id === item.id
        }));
      }
    } finally {
      this.isSwitchingDisplay = false;
    }
  }

  private sendKeys(keys: number[]): void {
    this.viewModel.getSession()?.sendKeys(keys);
  }

  private sendShortcut(shortcut: Shortcut): void {
    const session = this.viewModel.getSession();
    if (session) {
      sendShortcutKeys((keys: number[]) => session.sendKeys(keys), shortcut.keys, shortcut.keySequence);
    }
  }

  private shortcutSurfaceColor(color: string): string {
    return '#20' + color.replace('#', '');
  }

  private shortcutBorderColor(color: string): string {
    return '#80' + color.replace('#', '');
  }

  private showAddShortcutMenu(): void {
    const deletedBuiltins = this.shortcutManager.getDeletedBuiltinShortcuts();
    if (deletedBuiltins.length === 0) {
      this.callbacks.onOpenShortcutEditor?.();
      return;
    }
    const buttons: promptAction.Button[] = [
      { text: '新建快捷键', color: '#10B981' },
      { text: '恢复预置快捷键', color: '#5BA3D0' },
      { text: '取消', color: '#6B7280' }
    ];
    try {
      this.getUIContext().getPromptAction().showDialog({
        title: '添加快捷键',
        message: `有 ${deletedBuiltins.length} 个预置快捷键可恢复`,
        buttons: buttons
      }).then((result) => {
        if (result.index === 0) {
          this.callbacks.onOpenShortcutEditor?.();
        } else if (result.index === 1) {
          this.showRestoreBuiltinMenu(deletedBuiltins);
        }
      }).catch((e: Error) => {
        Logger.warn('GameMenuDialog', `添加快捷键弹窗交互失败: ${e.message}`);
      });
    } catch (e) {
      Logger.warn('GameMenuDialog', `添加快捷键弹窗唤起失败: ${e}`);
    }
  }

  private showRestoreBuiltinMenu(deletedBuiltins: Shortcut[]): void {
    const buttons: promptAction.Button[] = deletedBuiltins.map((s: Shortcut): promptAction.Button => {
      return { text: `${s.icon || ''} ${s.name}`, color: s.color || '#5BA3D0' };
    });
    buttons.push({ text: '全部恢复', color: '#10B981' });
    buttons.push({ text: '取消', color: '#6B7280' });
    try {
      this.getUIContext().getPromptAction().showDialog({
        title: '恢复预置快捷键',
        message: '选择要恢复的快捷键',
        buttons: buttons
      }).then(async (result) => {
        if (result.index < deletedBuiltins.length) {
          await this.shortcutManager.restoreBuiltinShortcut(deletedBuiltins[result.index].id);
          this.shortcuts = this.shortcutManager.getShortcuts();
        } else if (result.index === deletedBuiltins.length) {
          for (const s of deletedBuiltins) {
            await this.shortcutManager.restoreBuiltinShortcut(s.id);
          }
          this.shortcuts = this.shortcutManager.getShortcuts();
        }
      }).catch((e: Error) => {
        Logger.warn('GameMenuDialog', `恢复预置快捷键失败: ${e.message}`);
      });
    } catch (e) {
      Logger.warn('GameMenuDialog', `恢复预置快捷键弹窗唤起失败: ${e}`);
    }
  }

  private showTouchModeDialog(): void {
    const currentMode = this.currentTouchMode;
    const actions: ActionItem[] = TOUCH_MODE_MENU_OPTIONS.map((mode): ActionItem => {
      return {
        text: mode.title,
        subtitle: currentMode === mode.key ? '✓ 当前模式' : mode.subtitle,
        color: currentMode === mode.key ? '#10B981' : undefined,
        backgroundColor: currentMode === mode.key ? '#D1FAE5' : undefined,
        onClick: () => {
          this.currentTouchMode = mode.key;
          this.callbacks.onTouchModeChanged(mode.key);
        }
      };
    });
    const config: ActionDialogConfig = {
      title: '选择触摸模式',
      actions: actions,
      cancelText: '取消',
      onCancel: () => {}
    };
    this.touchModeDialogController = new CustomDialogController({
      builder: ActionDialog({ config }),
      alignment: DialogAlignment.Center,
      customStyle: true,
      backgroundColor: Color.Transparent
    });
    this.touchModeDialogController.open();
  }

  private showUsbDriverDialog(): void {
    const config: ConfirmDialogConfig = {
      title: '强制 USB 驱动接管',
      message: '放弃系统手柄接口 (GCK)，改由 USB 驱动直接处理手柄输入。\n\n仅在手柄输入异常或需要 USB 低延迟时使用。蓝牙手柄不受此选项影响。',
      cancelButton: { text: '取消', onClick: () => {} },
      confirmButton: {
        text: '接管',
        color: '#3B82F6',
        onClick: () => {
          this.callbacks.onForceUsbDriver?.();
          this.animateOut();
        }
      }
    };
    this.usbDriverDialogController = new CustomDialogController({
      builder: ConfirmDialog({ config }),
      alignment: DialogAlignment.Center,
      customStyle: true,
      backgroundColor: Color.Transparent
    });
    this.usbDriverDialogController.open();
  }

  // ── 码率辅助方法 ──
  private bitrateToSliderValue(bitrate: number): number {
    return Math.max(0, Math.min(1995, Math.round((bitrate - 500) / 100)));
  }

  private sliderValueToBitrate(value: number): number {
    return value * 100 + 500;
  }

  private formatBitrate(kbps: number): string {
    return kbps >= 1000 ? `${(kbps / 1000).toFixed(0)} Mbps` : `${kbps} kbps`;
  }

  /** 与 StreamViewModel 自动启动共用同一智能码率策略解析逻辑 */
  private async resolveEffectiveAbrMode(): Promise<string> {
    const savedMode = await PreferencesUtil.get<string>(SettingsKeys.ABR_MODE, 'balanced');
    const holdQualityOnLoss = await PreferencesUtil.get<boolean>(SettingsKeys.HOLD_QUALITY_ON_LOSS, false);
    if (holdQualityOnLoss) {
      return 'quality';
    }
    return savedMode || 'balanced';
  }

  private syncAbrToggleState(enabled: boolean): void {
    if (this.abrEnabled === enabled) {
      return;
    }
    this.isSyncingAbrToggle = true;
    this.abrEnabled = enabled;
    this.isSyncingAbrToggle = false;
  }

  private async handleToggleAbr(isOn: boolean): Promise<void> {
    if (this.isSyncingAbrToggle || this.isTogglingAbr) {
      return;
    }
    if (isOn === this.viewModel.isAbrEnabled()) {
      this.syncAbrToggleState(isOn);
      return;
    }
    this.isTogglingAbr = true;
    try {
      if (isOn) {
        if (!this.viewModel.getSession()) {
          this.syncAbrToggleState(this.viewModel.isAbrEnabled());
          ToastQueue.show({ message: '串流会话未就绪，无法启用智能码率', duration: 2000 });
          return;
        }
        const effectiveMode = await this.resolveEffectiveAbrMode();
        await this.viewModel.startAbr(effectiveMode);
        const actualEnabled = this.viewModel.isAbrEnabled();
        this.syncAbrToggleState(actualEnabled);
        if (actualEnabled) {
          ToastQueue.show({ message: '智能码率已启用', duration: 2000 });
        } else {
          ToastQueue.show({ message: '智能码率启用失败，请检查串流状态', duration: 2000 });
        }
      } else {
        await this.viewModel.stopAbr();
        const actualEnabled = this.viewModel.isAbrEnabled();
        this.syncAbrToggleState(actualEnabled);
        this.currentBitrate = this.viewModel.getCurrentBitrate();
        this.bitrateSliderValue = this.bitrateToSliderValue(this.currentBitrate);
        if (!actualEnabled) {
          ToastQueue.show({ message: '智能码率已关闭', duration: 2000 });
        } else {
          ToastQueue.show({ message: '智能码率关闭失败', duration: 2000 });
        }
      }
    } catch (err) {
      this.syncAbrToggleState(this.viewModel.isAbrEnabled());
      Logger.warn('GameMenuDialog', `切换智能码率失败: ${(err as Error).message}`);
      ToastQueue.show({
        message: isOn ? '智能码率启用失败' : '智能码率关闭失败',
        duration: 2000
      });
    } finally {
      this.isTogglingAbr = false;
    }
  }

  private applyBitrateChange(): void {
    if (this.bitrateDebounceTimer !== -1) {
      clearTimeout(this.bitrateDebounceTimer);
    }
    this.bitrateDebounceTimer = setTimeout(async () => {
      const newBitrate = this.sliderValueToBitrate(this.bitrateSliderValue);
      this.isAdjustingBitrate = true;
      try {
        const success = await this.viewModel.setBitrate(newBitrate);
        if (success) {
          this.currentBitrate = newBitrate;
          PreferencesUtil.put(SettingsKeys.BITRATE, newBitrate).catch(() => {});
          PreferencesUtil.put(SettingsKeys.ADAPTIVE_BITRATE, false).catch(() => {});
          ToastQueue.show({ message: `码率已调整为 ${this.formatBitrate(newBitrate)}`, duration: 2000 });
        } else {
          this.bitrateSliderValue = this.bitrateToSliderValue(this.currentBitrate);
          ToastQueue.show({ message: '码率调整失败', duration: 2000 });
        }
      } catch (err) {
        this.bitrateSliderValue = this.bitrateToSliderValue(this.currentBitrate);
        ToastQueue.show({ message: `码率调整失败: ${(err as Error).message}`, duration: 2000 });
      } finally {
        this.isAdjustingBitrate = false;
        this.bitrateDebounceTimer = -1;
      }
    }, BITRATE_DEBOUNCE_MS);
  }

  // ── 主机 DPI 选择 ──
  private async loadDisplayScaleOptions(): Promise<DisplayScaleOptions | null> {
    const generation = this.dpiMenuGeneration;
    this.isLoadingDpi = true;
    try {
      const options = await this.viewModel.getDisplayScaleOptions();
      if (!this.isDpiMenuVisible || generation !== this.dpiMenuGeneration) return null;
      if (options) {
        this.dpiScaleOptions = options;
      }
      return options;
    } catch (error) {
      if (this.isDpiMenuVisible && generation === this.dpiMenuGeneration) {
        this.dpiScaleOptions = null;
      }
      throw error instanceof Error ? error : new Error(String(error));
    } finally {
      if (generation === this.dpiMenuGeneration) {
        this.isLoadingDpi = false;
      }
    }
  }

  private async openDisplayScalePicker(): Promise<void> {
    if (this.isOpeningDpi || this.isApplyingDpi) return;
    const generation = this.dpiMenuGeneration;
    this.isOpeningDpi = true;
    try {
      const options = await this.loadDisplayScaleOptions();
      if (!this.isDpiMenuVisible || generation !== this.dpiMenuGeneration) return;
      if (!options) throw new Error('串流连接已不可用');
      this.showDisplayScalePicker(options);
    } catch (error) {
      if (!this.isDpiMenuVisible || generation !== this.dpiMenuGeneration) return;
      const message = error instanceof Error ? error.message : String(error);
      ToastQueue.show({ message: '读取主机 DPI 失败: ' + message, duration: 2400 });
    } finally {
      if (generation === this.dpiMenuGeneration) this.isOpeningDpi = false;
    }
  }

  private showDisplayScalePicker(options: DisplayScaleOptions): void {
    if (!options.scaleSetSupported || options.supportedScalePercents.length === 0) {
      ToastQueue.show({ message: '当前串流屏幕不支持调整 DPI', duration: 2200 });
      return;
    }
    const scales: number[] = [...options.supportedScalePercents].sort((a: number, b: number) => a - b);
    const pickerOptions: OptionItem[] = scales.map((scale: number): OptionItem => {
      let subtitle = '';
      if (scale === options.currentScalePercent) {
        subtitle = '当前值';
      } else if (scale === options.recommendedScalePercent) {
        subtitle = '推荐';
      }
      return {
        title: scale.toString() + '%',
        subtitle: subtitle,
        value: scale
      };
    });
    const config: OptionPickerDialogConfig = {
      title: '主机 DPI',
      subtitle: options.friendlyName || options.displayName || '主机显示器',
      options: pickerOptions,
      selectedValue: options.currentScalePercent ?? undefined,
      onSelect: (option: OptionItem) => {
        this.applyDisplayScale(option).catch(() => {});
      },
      onCancel: () => {},
      closeOnSelect: true
    };
    if (!this.isDpiMenuVisible) return;
    this.dpiPickerDialogController = new CustomDialogController({
      builder: OptionPickerDialog({ config }),
      alignment: DialogAlignment.Bottom,
      customStyle: true,
      backgroundColor: Color.Transparent
    });
    this.dpiPickerDialogController.open();
  }

  private async applyDisplayScale(option: OptionItem): Promise<void> {
    if (typeof option.value !== 'number' || this.isApplyingDpi) return;
    const generation = this.dpiMenuGeneration;
    this.isApplyingDpi = true;
    try {
      const result: DisplayScaleResult | null = await this.viewModel.setDisplayScale(option.value);
      if (!this.isDpiMenuVisible || generation !== this.dpiMenuGeneration) return;
      if (!result || !result.success) {
        ToastQueue.show({ message: result?.statusMessage || '主机 DPI 调整失败', duration: 2200 });
        return;
      }
      if (this.dpiScaleOptions) {
        this.dpiScaleOptions = {
          statusCode: this.dpiScaleOptions.statusCode,
          statusMessage: this.dpiScaleOptions.statusMessage,
          success: this.dpiScaleOptions.success,
          displayName: result.displayName,
          deviceId: result.deviceId,
          friendlyName: result.displayName || this.dpiScaleOptions.friendlyName,
          isPrimary: this.dpiScaleOptions.isPrimary,
          currentScalePercent: result.currentScalePercent,
          recommendedScalePercent: this.dpiScaleOptions.recommendedScalePercent,
          supportedScalePercents: result.supportedScalePercents,
          scaleSetSupported: this.dpiScaleOptions.scaleSetSupported
        };
      }
      ToastQueue.show({
        message: result.effectiveImmediately
          ? `主机 DPI 已调整为 ${option.value}%`
          : `已提交 DPI ${option.value}%，尚未确认生效`,
        duration: 2200
      });
    } catch (error) {
      if (!this.isDpiMenuVisible || generation !== this.dpiMenuGeneration) return;
      ToastQueue.show({ message: '主机 DPI 调整失败: ' + (error instanceof Error ? error.message : String(error)), duration: 2200 });
    } finally {
      if (generation === this.dpiMenuGeneration) this.isApplyingDpi = false;
    }
  }

  private async loadGyroSettings(): Promise<void> {
    this.hasGyroscope = DeviceSensorService.getInstance().hasGyroscope();
    const gyroAssist = GyroAssistService.getInstance();
    this.gyroEnabled = gyroAssist.enabled;
    this.gyroSensitivity = gyroAssist.sensitivityMultiplier;
    this.gyroInvertX = gyroAssist.invertX;
    this.gyroInvertY = gyroAssist.invertY;
    this.gyroActivationKey = gyroAssist.activationKey;
  }

  private async loadCustomKeyProfiles(): Promise<void> {
    try {
      await CustomKeyStore.init();
      this.customKeyProfileNames = await CustomKeyStore.getProfileNames();
      this.customKeyActiveProfile = await CustomKeyStore.getActiveProfileName();
    } catch (_) {}
  }

  private async saveGyroSetting(key: string, value: string | boolean | number): Promise<void> {
    try {
      await PreferencesUtil.put(key, value);
    } catch (error) {
      Logger.error('GameMenuDialog', '[GyroAssist] 保存设置失败:', error);
    }
  }

  private applyAudioVibrationSettings(persist: boolean): void {
    this.viewModel.updateAudioVibrationSettings(
      this.audioVibrationEnabled,
      this.audioVibrationStrength,
      this.audioVibrationSceneMode
    );
    if (!persist) return;
    PreferencesUtil.put(SettingsKeys.ENABLE_AUDIO_VIBRATION, this.audioVibrationEnabled).catch(() => {});
    PreferencesUtil.put(SettingsKeys.AUDIO_VIBRATION_STRENGTH, this.audioVibrationStrength).catch(() => {});
    PreferencesUtil.put(SettingsKeys.AUDIO_VIBRATION_SCENE_MODE, this.audioVibrationSceneMode).catch(() => {});
  }

  private handleToggleMicrophone(): void {
    if (this.isTogglingMic) return;
    const session = this.viewModel.getSession();
    if (!session?.hasMicrophoneStream()) {
      ToastQueue.show({ message: '主机未请求麦克风或未开启虚拟麦克风', duration: 1800 });
      return;
    }
    this.isTogglingMic = true;
    session.toggleMicrophone().then((active: boolean) => {
      this.micActive = active;
      this.micDetail = session.microphoneDetail() || '';
      ToastQueue.show({
        message: this.micDetail || (active ? '麦克风已开启' : '麦克风已关闭'),
        duration: 1800
      });
    }).catch((error: Error) => {
      this.refreshMic();
      ToastQueue.show({ message: error.message || '麦克风连接失败', duration: 2500 });
    }).finally(() => {
      this.isTogglingMic = false;
    });
  }

  private isTrackpadMode(): boolean {
    return this.currentTouchMode === TouchMode.TRACKPAD || this.currentTouchMode === TouchMode.DS5_TOUCHPAD_ZONE;
  }

  build() {
    Stack({ alignContent: Alignment.End }) {
      // 点击遮罩关闭菜单
      Column()
        .width('100%')
        .height('100%')
        .onClick(() => {
          this.animateOut();
        })

      // V6.6 悬浮式控制中心卡片（宽屏最大 360vp，四圆角 20vp + 1vp 细边框）
      Column() {
        this.DrawerHeader()
        this.TabSegmentBar()
        this.QuickTilesBar()

        // 主内容滚动区（与头部/标签/底部对齐在统一 16vp 左右轨道）
        Scroll() {
          Column({ space: this.isCompactLandscape ? 8 : 10 }) {
            if (this.activeTab === TAB_SCREEN) {
              this.ScreenTabContent()
            } else if (this.activeTab === TAB_INPUT) {
              this.InputTabContent()
            } else if (this.activeTab === TAB_CONNECTION) {
              this.ConnectionTabContent()
            } else {
              this.SessionTabContent()
            }
          }
          .width('100%')
          .padding({
            left: 16,
            right: 16,
            top: this.isCompactLandscape ? 6 : 8,
            bottom: 14
          })
        }
        .layoutWeight(1)
        .width('100%')
        .scrollBar(BarState.Off)
        .edgeEffect(EdgeEffect.Spring)

        this.DrawerFooter()
      }
      .width(this.drawerWidthVp)
      .constraintSize({ maxWidth: 360 })
      .height('100%')
      .margin({
        top: this.panelMarginVp,
        bottom: this.panelMarginVp,
        right: this.panelMarginVp,
        left: this.panelMarginVp
      })
      .backgroundColor('#F0181F2E')
      .backdropBlur(OV_CARD_BLUR)
      .border({ width: 1, color: '#2C374B' })
      .borderRadius(20)
      .clip(true)
      .shadow({ radius: 28, color: '#66050913', offsetY: 6 })
      .translate({ x: this.drawerOffsetX })
    }
    .width('100%')
    .height('100%')
    .backgroundColor('#66050913')
  }

  @Builder
  DrawerHeader() {
    Row({ space: 8 }) {
      Column({ space: 3 }) {
        Row({ space: 6 }) {
          Text(this.hostDisplayTitle.length > 0 ? this.hostDisplayTitle : 'PiuLink 控制中心')
            .fontSize(this.isCompactLandscape ? OV_FONT_LG : OV_FONT_XL)
            .fontWeight(FontWeight.Bold)
            .fontColor(StreamMenuColors.TextBright)
            .maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis })
            .constraintSize({ maxWidth: 230 })

          if (this.viewModel.actualHdr) {
            Text('HDR')
              .fontSize(OV_FONT_XS)
              .fontWeight(FontWeight.Bold)
              .fontColor('#111827')
              .padding({ left: 6, right: 6, top: 2, bottom: 2 })
              .borderRadius(8)
              .backgroundColor('#FBBF24')
          }
        }

        Row({ space: 5 }) {
          Circle()
            .width(6)
            .height(6)
            .fill('#22C55E')
          Text(this.viewModel.streamConfig
            ? `${this.viewModel.streamConfig.fps} FPS · ${this.formatBitrate(this.currentBitrate)}`
            : '串流连接中')
            .fontSize(OV_FONT_XS)
            .fontColor('#96A7BF')
            .maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis })
        }
      }
      .alignItems(HorizontalAlign.Start)
      .layoutWeight(1)

      Text('✕')
        .fontSize(13)
        .fontWeight(FontWeight.Bold)
        .fontColor('#B1BDD1')
        .width(30)
        .height(30)
        .textAlign(TextAlign.Center)
        .borderRadius(10)
        .backgroundColor('#222C3E')
        .border({ width: 1, color: '#2C374B' })
        .onClick(() => this.animateOut())
    }
    .width('100%')
    .padding({
      left: 16,
      right: 16,
      top: this.isCompactLandscape ? 10 : 16,
      bottom: this.isCompactLandscape ? 8 : 10
    })
  }

  /**
   * 顶部 4 快捷磁贴：键盘 / 切屏 / HUD / 触控板·直触（等宽 4 列，16vp 外边距对齐）
   */
  @Builder
  QuickTilesBar() {
    Row({ space: 8 }) {
      this.QuickTile(
        $r('app.media.ic_keyboard'),
        '键盘',
        false,
        () => {
          this.callbacks.onToggleKeyboard?.();
          this.animateOut();
        }
      )
      this.QuickTile(
        $r('app.media.ic_display'),
        this.hostDisplays.length > 1 ? `切屏(${this.hostDisplays.length})` : '切屏',
        this.superScreenActiveLocal,
        () => {
          this.handleQuickSwitchDisplay();
        }
      )
      this.QuickTile(
        $r('app.media.ic_pulse'),
        'HUD',
        this.showOverlayLocal,
        () => {
          this.viewModel.toggleOverlay();
          this.showOverlayLocal = this.viewModel.showOverlay;
        }
      )
      this.QuickTile(
        this.isTrackpadMode() ? $r('app.media.ic_mouse') : $r('app.media.ic_touch'),
        this.isTrackpadMode() ? '触控板' : '直触',
        this.isTrackpadMode(),
        () => {
          const next = this.isTrackpadMode() ? TouchMode.DIRECT : TouchMode.TRACKPAD;
          this.currentTouchMode = next;
          this.callbacks.onTouchModeChanged(next);
        }
      )
    }
    .width('100%')
    .padding({ left: 16, right: 16, bottom: this.isCompactLandscape ? 6 : 10 })
  }

  @Builder
  QuickTile(icon: Resource, label: string, active: boolean, onClick: () => void) {
    Column({ space: 4 }) {
      Image(icon)
        .width(this.isCompactLandscape ? 16 : 18)
        .height(this.isCompactLandscape ? 16 : 18)
        .fillColor(active ? StreamMenuColors.OnAccent : StreamMenuColors.TextBright)
      Text(label)
        .fontSize(OV_FONT_SM)
        .fontWeight(FontWeight.Medium)
        .fontColor(active ? StreamMenuColors.OnAccent : StreamMenuColors.TextMedium)
        .maxLines(1)
        .textOverflow({ overflow: TextOverflow.Ellipsis })
    }
    .layoutWeight(1)
    .height(this.isCompactLandscape ? 48 : 56)
    .justifyContent(FlexAlign.Center)
    .borderRadius(14)
    .backgroundColor(active ? '#3261E7' : '#222C3E')
    .border({ width: 1, color: active ? '#6694B7FF' : '#2C374B' })
    .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.96 })
    .onClick(onClick)
  }

  /**
   * 4 标签页导航栏：屏幕 / 输入 / 连接 / 会话（满宽等分，16vp 外边距防溢出）
   */
  @Builder
  TabSegmentBar() {
    Column() {
      Row({ space: 4 }) {
        ForEach(TAB_LABELS, (label: string, idx: number) => {
          Text(label)
            .fontSize(OV_FONT_MD)
            .fontWeight(this.activeTab === idx ? FontWeight.Bold : FontWeight.Medium)
            .fontColor(this.activeTab === idx ? '#FFFFFF' : '#B1BDD1')
            .textAlign(TextAlign.Center)
            .layoutWeight(1)
            .height(this.isCompactLandscape ? 30 : 34)
            .borderRadius(9)
            .backgroundColor(this.activeTab === idx ? '#3261E7' : Color.Transparent)
            .onClick(() => {
              this.activeTab = idx;
              if (idx === TAB_SCREEN && this.hostDisplays.length === 0 && this.callbacks.onRefreshDisplays) {
                this.refreshHostDisplays();
              }
            })
        }, (label: string, idx: number) => `${idx}_${label}`)
      }
      .width('100%')
      .padding(3)
      .borderRadius(12)
      .backgroundColor('#222C3E')
      .border({ width: 1, color: '#2C374B' })
    }
    .width('100%')
    .padding({ left: 16, right: 16, bottom: this.isCompactLandscape ? 6 : 10 })
  }

  /**
   * 悬浮控制中心底部操作栏（1vp 顶部细线，左：断开连接，右：退出串流）
   */
  @Builder
  DrawerFooter() {
    Row() {
      Text('断开连接 ›')
        .fontSize(OV_FONT_MD)
        .fontWeight(FontWeight.Medium)
        .fontColor('#94B7FF')
        .padding({ top: 6, bottom: 6, right: 8 })
        .onClick(() => {
          this.callbacks.onDisconnect();
          this.callbacks.onClose?.();
        })

      Blank()

      Text('退出串流')
        .fontSize(OV_FONT_MD)
        .fontWeight(FontWeight.Bold)
        .fontColor('#FF949A')
        .padding({ left: 14, right: 14, top: 7, bottom: 7 })
        .borderRadius(10)
        .backgroundColor('#47212C')
        .border({ width: 1, color: '#66FF949A' })
        .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.96 })
        .onClick(() => {
          this.callbacks.onQuitGame();
          this.callbacks.onClose?.();
        })
    }
    .width('100%')
    .padding({
      left: 16,
      right: 16,
      top: this.isCompactLandscape ? 8 : 10,
      bottom: this.isCompactLandscape ? 10 : 12
    })
    .border({ width: { top: 1 }, color: '#2C374B' })
  }

  // ===========================================================================
  // Tab 1 — 屏幕 (SCREEN)
  // ===========================================================================
  @Builder
  ScreenTabContent() {
    // 隐私屏 & 超级屏
    Column({ space: 8 }) {
      Row() {
        Column({ space: 2 }) {
          Text('隐私屏（隐藏被控端）')
            .fontSize(OV_FONT_LG)
            .fontWeight(FontWeight.Medium)
            .fontColor(StreamMenuColors.TextBright)
          Text('串流期间关闭主机物理显示器以保护隐私与省电')
            .fontSize(OV_FONT_SM)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Toggle({ type: ToggleType.Switch, isOn: this.hostScreenOffLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(42)
          .height(22)
          .onChange((isOn: boolean) => {
            this.hostScreenOffLocal = isOn;
            this.callbacks.onToggleHostScreenOff?.(isOn);
          })
      }
      .width('100%')

      Row().width('100%').height(1).backgroundColor(StreamMenuColors.Divider)

      Row() {
        Column({ space: 2 }) {
          Text('断开后锁定主机')
            .fontSize(OV_FONT_LG)
            .fontWeight(FontWeight.Medium)
            .fontColor(StreamMenuColors.TextBright)
          Text('串流退出或断开后自动锁定目标 Windows 主机桌面')
            .fontSize(OV_FONT_SM)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Toggle({ type: ToggleType.Switch, isOn: this.lockOnDisconnectLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(42)
          .height(22)
          .onChange((isOn: boolean) => {
            this.lockOnDisconnectLocal = isOn;
            this.callbacks.onToggleLockOnDisconnect?.(isOn);
          })
      }
      .width('100%')

      Row().width('100%').height(1).backgroundColor(StreamMenuColors.Divider)

      Row({ space: 10 }) {
        Column({ space: 2 }) {
          Text('超级屏 (Super Screen)')
            .fontSize(OV_FONT_LG)
            .fontWeight(FontWeight.Medium)
            .fontColor(StreamMenuColors.TextBright)
          Text(this.superScreenActiveLocal ? '已启用虚拟独占屏，可随时恢复' : '切换至虚拟高刷独占屏并息屏物理显示器')
            .fontSize(OV_FONT_SM)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Text(this.isTogglingSuperScreen ? '切换中...' : (this.superScreenActiveLocal ? '退出超级屏' : '进入超级屏'))
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Bold)
          .fontColor(this.superScreenActiveLocal ? '#FF949A' : '#FFFFFF')
          .padding({ left: 12, right: 12, top: 7, bottom: 7 })
          .borderRadius(10)
          .backgroundColor(this.superScreenActiveLocal ? '#47212C' : '#3261E7')
          .opacity(this.isTogglingSuperScreen ? 0.6 : 1.0)
          .onClick(async () => {
            if (this.isTogglingSuperScreen || !this.callbacks.onToggleSuperScreen) return;
            const targetEnter = !this.superScreenActiveLocal;
            this.isTogglingSuperScreen = true;
            try {
              const ok = await this.callbacks.onToggleSuperScreen(targetEnter);
              if (ok) {
                this.superScreenActiveLocal = targetEnter;
                this.refreshHostDisplays();
              }
            } finally {
              this.isTogglingSuperScreen = false;
            }
          })
      }
      .width('100%')
    }
    .width('100%')
    .padding(12)
    .cardStyle()

    // 主机屏幕列表 + 刷新 + 扩展虚拟屏
    Column({ space: 8 }) {
      Row() {
        Image($r('app.media.ic_display'))
          .width(15)
          .height(15)
          .fillColor(StreamMenuColors.TextBright)
        Text(' 主机屏幕列表')
          .fontSize(OV_FONT_LG)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.TextBright)
        Blank()
        Row({ space: 4 }) {
          Image($r('app.media.ic_refresh'))
            .width(13)
            .height(13)
            .fillColor(StreamMenuColors.AccentBlueText)
          Text(this.isLoadingDisplays ? '刷新中' : '刷新')
            .fontSize(OV_FONT_SM)
            .fontColor(StreamMenuColors.AccentBlueText)
        }
        .padding({ left: 8, right: 8, top: 4, bottom: 4 })
        .borderRadius(10)
        .backgroundColor(StreamMenuColors.BlueSurface)
        .onClick(() => this.refreshHostDisplays())
      }
      .width('100%')

      if (this.hostDisplays.length === 0) {
        Text(this.isLoadingDisplays ? '正在获取主机屏幕...' : '暂无可用显示器信息，点击右上角刷新')
          .fontSize(OV_FONT_SM)
          .fontColor(StreamMenuColors.TextFaint)
          .width('100%')
          .padding({ top: 4, bottom: 4 })
      } else {
        Column({ space: 6 }) {
          ForEach(this.hostDisplays, (item: StreamDisplayItem) => {
            Row({ space: 8 }) {
              Column({ space: 2 }) {
                Row({ space: 5 }) {
                  Text(item.label)
                    .fontSize(OV_FONT_MD)
                    .fontWeight(item.isCapturing ? FontWeight.Bold : FontWeight.Medium)
                    .fontColor(StreamMenuColors.TextBright)
                    .maxLines(1)
                    .textOverflow({ overflow: TextOverflow.Ellipsis })
                  if (item.isPrimary) {
                    Text('主屏')
                      .fontSize(OV_FONT_XS)
                      .fontColor(StreamMenuColors.AccentBlueText)
                      .padding({ left: 5, right: 5, top: 1, bottom: 1 })
                      .borderRadius(6)
                      .backgroundColor(StreamMenuColors.BlueSurface)
                  }
                  if (item.isVirtual) {
                    Text('虚拟')
                      .fontSize(OV_FONT_XS)
                      .fontColor(StreamMenuColors.AccentPinkText)
                      .padding({ left: 5, right: 5, top: 1, bottom: 1 })
                      .borderRadius(6)
                      .backgroundColor(StreamMenuColors.PinkSurface)
                  }
                }
                if (item.detail.length > 0) {
                  Text(item.detail)
                    .fontSize(OV_FONT_XS)
                    .fontColor(StreamMenuColors.TextFaint)
                }
              }
              .alignItems(HorizontalAlign.Start)
              .layoutWeight(1)

              Text(item.isCapturing ? '当前捕获' : '切换')
                .fontSize(OV_FONT_SM)
                .fontWeight(FontWeight.Medium)
                .fontColor(item.isCapturing ? StreamMenuColors.Success : StreamMenuColors.TextMedium)
            }
            .width('100%')
            .padding({ left: 10, right: 10, top: 8, bottom: 8 })
            .borderRadius(10)
            .backgroundColor(item.isCapturing ? StreamMenuColors.SelectedSurface : StreamMenuColors.Control)
            .border({ width: 1, color: item.isCapturing ? StreamMenuColors.AccentBlue : StreamMenuColors.Border })
            .onClick(() => this.switchToDisplay(item))
          }, (item: StreamDisplayItem) => `${item.id}_${item.isCapturing ? '1' : '0'}`)
        }
        .width('100%')
      }

      Row({ space: 8 }) {
        Text('扩展虚拟屏')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.AccentBlueText)
          .textAlign(TextAlign.Center)
          .layoutWeight(1)
          .padding({ top: 8, bottom: 8 })
          .borderRadius(10)
          .backgroundColor(StreamMenuColors.BlueSurface)
          .border({ width: 1, color: StreamMenuColors.BlueBorder })
          .onClick(async () => {
            if (!this.callbacks.onExtendVirtualDisplay) return;
            const ok = await this.callbacks.onExtendVirtualDisplay();
            if (ok) this.refreshHostDisplays();
          })

        Text('关闭扩展屏')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.AccentPinkText)
          .textAlign(TextAlign.Center)
          .layoutWeight(1)
          .padding({ top: 8, bottom: 8 })
          .borderRadius(10)
          .backgroundColor(StreamMenuColors.PinkSurface)
          .border({ width: 1, color: StreamMenuColors.PinkBorder })
          .onClick(async () => {
            if (!this.callbacks.onCloseVirtualExtension) return;
            const ok = await this.callbacks.onCloseVirtualExtension();
            if (ok) this.refreshHostDisplays();
          })
      }
      .width('100%')
    }
    .width('100%')
    .padding(12)
    .cardStyle()

    // 画面缩放 & 主机 DPI
    Column({ space: 8 }) {
      Row() {
        Image($r('app.media.ic_magnifying_glass'))
          .width(15)
          .height(15)
          .fillColor(StreamMenuColors.TextBright)
        Text(' 画面缩放与平移')
          .fontSize(OV_FONT_LG)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.TextBright)
        Blank()
        Text('重置画面')
          .fontSize(OV_FONT_SM)
          .fontColor(StreamMenuColors.AccentBlueText)
          .padding({ left: 8, right: 8, top: 4, bottom: 4 })
          .borderRadius(10)
          .backgroundColor(StreamMenuColors.BlueSurface)
          .margin({ right: 8 })
          .onClick(() => {
            this.callbacks.onResetPanZoom?.();
          })
        Toggle({ type: ToggleType.Switch, isOn: this.isPanZoomActiveLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            if (isOn !== this.isPanZoomActiveLocal) {
              this.isPanZoomActiveLocal = isOn;
              this.callbacks.onTogglePanZoom?.();
            }
          })
      }
      .width('100%')

      Row().width('100%').height(1).backgroundColor(StreamMenuColors.Divider)

      Row() {
        Image($r('app.media.ic_dial'))
          .width(15)
          .height(15)
          .fillColor(StreamMenuColors.TextBright)
        Text(' 主机显示缩放 (DPI)')
          .fontSize(OV_FONT_MD)
          .fontColor(StreamMenuColors.TextMedium)
        Blank()
        Text(this.isLoadingDpi ? '读取中...' : (this.dpiScaleOptions?.currentScalePercent ? `${this.dpiScaleOptions.currentScalePercent}%` : '选择档位 ›'))
          .fontSize(OV_FONT_MD)
          .fontColor(StreamMenuColors.AccentBlueText)
      }
      .width('100%')
      .padding({ top: 2, bottom: 2 })
      .onClick(() => {
        this.openDisplayScalePicker().catch(() => {});
      })

      if (deviceInfo.deviceType === '2in1') {
        Row().width('100%').height(1).backgroundColor(StreamMenuColors.Divider)
        Row() {
          Text(this.isFullscreen ? '切换窗口模式' : '切换全屏模式')
            .fontSize(OV_FONT_MD)
            .fontColor(StreamMenuColors.TextMedium)
          Blank()
          Text('切换 ›')
            .fontSize(OV_FONT_MD)
            .fontColor(StreamMenuColors.AccentBlueText)
        }
        .width('100%')
        .onClick(() => {
          this.callbacks.onToggleWindowMode?.();
          this.animateOut();
        })
      }
    }
    .width('100%')
    .padding(12)
    .cardStyle()

    // 屏幕方向快速切换
    Column({ space: 8 }) {
      Text('屏幕方向')
        .fontSize(OV_FONT_LG)
        .fontWeight(FontWeight.Medium)
        .fontColor(StreamMenuColors.TextBright)
        .width('100%')

      Row({ space: 6 }) {
        this.OrientationModePill('自动旋转', 'auto')
        this.OrientationModePill('横屏', 'landscape')
        this.OrientationModePill('竖屏', 'portrait')
      }
      .width('100%')
      .padding(3)
      .borderRadius(12)
      .backgroundColor(StreamMenuColors.Control)
    }
    .width('100%')
    .padding(12)
    .cardStyle()

    // 悬浮按钮闲置半透明与隐藏开关
    Column({ space: 8 }) {
      Row() {
        Column({ space: 2 }) {
          Text('悬浮按钮闲置半透明')
            .fontSize(OV_FONT_MD)
            .fontColor(StreamMenuColors.TextBright)
          Text('约 4 秒无操作后自动淡化至半透明，降低画面遮挡')
            .fontSize(OV_FONT_XS)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Toggle({ type: ToggleType.Switch, isOn: this.floatingHandleAutoDimLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            this.floatingHandleAutoDimLocal = isOn;
            this.callbacks.onToggleFloatingHandleAutoDim?.(isOn);
          })
      }
      .width('100%')

      Row().width('100%').height(1).backgroundColor(StreamMenuColors.Divider)

      Row() {
        Column({ space: 2 }) {
          Text('隐藏左侧悬浮球')
            .fontSize(OV_FONT_MD)
            .fontColor(StreamMenuColors.TextBright)
          Text('隐藏后仍可通过系统返回手势呼出串流菜单')
            .fontSize(OV_FONT_XS)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Toggle({ type: ToggleType.Switch, isOn: this.hideLeftFloatingBallLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            this.hideLeftFloatingBallLocal = isOn;
            this.callbacks.onToggleHideLeftFloatingBall?.(isOn);
          })
      }
      .width('100%')

      Row().width('100%').height(1).backgroundColor(StreamMenuColors.Divider)

      Row() {
        Column({ space: 2 }) {
          Text('隐藏右侧键盘悬浮条')
            .fontSize(OV_FONT_MD)
            .fontColor(StreamMenuColors.TextBright)
          Text('隐藏右侧快捷功能与键盘悬浮条')
            .fontSize(OV_FONT_XS)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Toggle({ type: ToggleType.Switch, isOn: this.hideRightQuickDockLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            this.hideRightQuickDockLocal = isOn;
            this.callbacks.onToggleHideRightQuickDock?.(isOn);
          })
      }
      .width('100%')
    }
    .width('100%')
    .padding(12)
    .cardStyle()
  }

  @Builder
  OrientationModePill(label: string, mode: 'auto' | 'landscape' | 'portrait') {
    Text(label)
      .fontSize(OV_FONT_MD)
      .fontWeight(this.screenOrientationLocal === mode ? FontWeight.Bold : FontWeight.Medium)
      .fontColor(this.screenOrientationLocal === mode ? StreamMenuColors.OnAccent : StreamMenuColors.TextMedium)
      .textAlign(TextAlign.Center)
      .layoutWeight(1)
      .padding({ top: 7, bottom: 7 })
      .borderRadius(9)
      .backgroundColor(this.screenOrientationLocal === mode ? StreamMenuColors.AccentBlue : Color.Transparent)
      .onClick(() => {
        if (this.screenOrientationLocal !== mode) {
          this.screenOrientationLocal = mode;
          this.callbacks.onChangeScreenOrientation?.(mode);
        }
      })
  }

  // ===========================================================================
  // Tab 2 — 输入 (INPUT)
  // ===========================================================================
  @Builder
  InputTabContent() {
    // 触控模式分段胶囊 + 灵敏度 + 本地光标
    Column({ space: 8 }) {
      Row() {
        Text('触控模式')
          .fontSize(OV_FONT_LG)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.TextBright)
        Blank()
        Text('触控手势说明')
          .fontSize(OV_FONT_SM)
          .fontColor(StreamMenuColors.AccentBlueText)
          .padding({ left: 8, right: 8, top: 3, bottom: 3 })
          .borderRadius(8)
          .backgroundColor(StreamMenuColors.BlueSurface)
          .margin({ right: 8 })
          .onClick(() => {
            const guide = new CustomDialogController({
              builder: TouchGesturesGuideDialog({}),
              autoCancel: true,
              customStyle: true,
              alignment: DialogAlignment.Center
            });
            guide.open();
          })
        Text('更多模式 ›')
          .fontSize(OV_FONT_SM)
          .fontColor(StreamMenuColors.AccentBlueText)
          .onClick(() => this.showTouchModeDialog())
      }
      .width('100%')

      Row({ space: 6 }) {
        this.TouchModePill('触控板', TouchMode.TRACKPAD)
        this.TouchModePill('直接触控', TouchMode.DIRECT)
      }
      .width('100%')
      .padding(3)
      .borderRadius(12)
      .backgroundColor(StreamMenuColors.Control)

      // 触控板灵敏度
      Column({ space: 2 }) {
        Row() {
          Text('触控板灵敏度')
            .fontSize(OV_FONT_MD)
            .fontColor(StreamMenuColors.TextMedium)
          Blank()
          Text(`${this.touchpadSensitivityLocal.toFixed(1)}x`)
            .fontSize(OV_FONT_MD)
            .fontWeight(FontWeight.Medium)
            .fontColor(StreamMenuColors.AccentBlueText)
        }
        .width('100%')

        Slider({
          value: this.touchpadSensitivityLocal,
          min: 0.5,
          max: 3.0,
          step: 0.1,
          style: SliderStyle.OutSet
        })
          .width('100%')
          .blockColor(StreamMenuColors.AccentBlue)
          .trackColor(StreamMenuColors.Track)
          .selectedColor(StreamMenuColors.AccentBlue)
          .sliderInteractionMode(SliderInteraction.SLIDE_ONLY)
          .onChange((value: number, mode: SliderChangeMode) => {
            const rounded = Math.round(value * 10) / 10;
            this.touchpadSensitivityLocal = rounded;
            if (mode === SliderChangeMode.End || mode === SliderChangeMode.Click || mode === SliderChangeMode.Moving) {
              this.callbacks.onTouchpadSensitivityChange?.(rounded);
            }
          })
      }
      .width('100%')

      Row().width('100%').height(1).backgroundColor(StreamMenuColors.Divider)

      // 本地光标开关
      Row() {
        Column({ space: 2 }) {
          Text('显示本地光标')
            .fontSize(OV_FONT_MD)
            .fontColor(StreamMenuColors.TextBright)
          Text('双光标模式，降低视觉延迟感')
            .fontSize(OV_FONT_XS)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Toggle({ type: ToggleType.Switch, isOn: this.showLocalCursorLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            this.showLocalCursorLocal = isOn;
            this.callbacks.onToggleLocalCursor?.(isOn);
          })
      }
      .width('100%')

      Row().width('100%').height(1).backgroundColor(StreamMenuColors.Divider)

      // 3D 游戏视角开关（滑动旋转视角）
      Row() {
        Column({ space: 2 }) {
          Text('3D 游戏视角')
            .fontSize(OV_FONT_MD)
            .fontColor(StreamMenuColors.TextBright)
          Text('单指滑动直接发送相对鼠标增量')
            .fontSize(OV_FONT_XS)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Toggle({ type: ToggleType.Switch, isOn: this.gameLookModeLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            this.gameLookModeLocal = isOn;
            this.callbacks.onToggleGameLook?.(isOn);
          })
      }
      .width('100%')

      Row().width('100%').height(1).backgroundColor(StreamMenuColors.Divider)

      // 底部独立快捷键栏开关（0 遮挡远程画面）
      Row() {
        Column({ space: 2 }) {
          Text('底部快捷键栏')
            .fontSize(OV_FONT_MD)
            .fontColor(StreamMenuColors.TextBright)
          Text('独立停靠于屏幕最底端，不遮挡远程桌面')
            .fontSize(OV_FONT_XS)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Toggle({ type: ToggleType.Switch, isOn: this.showBottomShortcutBarLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            this.showBottomShortcutBarLocal = isOn;
            this.callbacks.onToggleBottomShortcutBar?.(isOn);
          })
      }
      .width('100%')
    }
    .width('100%')
    .padding(12)
    .cardStyle()

    // 快捷动作对：屏幕键盘 + 发送剪贴板
    Row({ space: 8 }) {
      Row({ space: 6 }) {
        Image($r('app.media.ic_keyboard'))
          .width(16)
          .height(16)
          .fillColor(StreamMenuColors.TextBright)
        Text('屏幕键盘')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.TextBright)
      }
      .layoutWeight(1)
      .height(40)
      .justifyContent(FlexAlign.Center)
      .cardStyle()
      .onClick(() => {
        this.callbacks.onToggleKeyboard?.();
        this.animateOut();
      })

      Row({ space: 6 }) {
        Image($r('app.media.ic_copy'))
          .width(16)
          .height(16)
          .fillColor(StreamMenuColors.AccentBlueText)
        Text(this.isSyncingClipboard ? '发送中...' : '发送剪贴板')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.AccentBlueText)
      }
      .layoutWeight(1)
      .height(40)
      .justifyContent(FlexAlign.Center)
      .cardStyle()
      .onClick(async () => {
        if (this.isSyncingClipboard || !this.callbacks.onSyncClipboard) return;
        this.isSyncingClipboard = true;
        try {
          await this.callbacks.onSyncClipboard();
        } finally {
          this.isSyncingClipboard = false;
        }
      })
    }
    .width('100%')

    // 快捷布局对：右侧按钮 + WASD 布局（与 V6.6 操控页 1:1 对齐）
    Row({ space: 8 }) {
      Row({ space: 6 }) {
        Text('⚙')
          .fontSize(14)
          .fontColor(StreamMenuColors.TextBright)
        Text('右侧按钮')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.TextBright)
      }
      .layoutWeight(1)
      .height(40)
      .justifyContent(FlexAlign.Center)
      .cardStyle()
      .onClick(() => {
        this.callbacks.onOpenRightDockEditor?.();
        this.animateOut();
      })

      Row({ space: 6 }) {
        Text('⊕')
          .fontSize(14)
          .fontColor(StreamMenuColors.AccentBlueText)
        Text('WASD 布局')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.AccentBlueText)
      }
      .layoutWeight(1)
      .height(40)
      .justifyContent(FlexAlign.Center)
      .cardStyle()
      .onClick(() => {
        this.callbacks.onEditWasdLayout?.();
        this.animateOut();
      })
    }
    .width('100%')

    // 虚拟按键 WASD 开关
    Column({ space: 6 }) {
      Row() {
        Column({ space: 2 }) {
          Text('虚拟按键 WASD')
            .fontSize(OV_FONT_LG)
            .fontWeight(FontWeight.Medium)
            .fontColor(StreamMenuColors.TextBright)
          Text('左下角方向摇杆，支持位置、大小与透明度调节')
            .fontSize(OV_FONT_SM)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Toggle({ type: ToggleType.Switch, isOn: this.showVirtualWasdLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(42)
          .height(22)
          .onChange((isOn: boolean) => {
            this.showVirtualWasdLocal = isOn;
            this.callbacks.onToggleVirtualWasd?.(isOn);
          })
      }
      .width('100%')
    }
    .width('100%')
    .padding(12)
    .cardStyle()

    // 远程麦克风（USB/IP / 语音）
    Column({ space: 6 }) {
      Row() {
        Image(this.micActive ? $r('app.media.ic_microphone') : $r('app.media.ic_microphone_slash'))
          .width(16)
          .height(16)
          .fillColor(this.micActive ? StreamMenuColors.Success : StreamMenuColors.TextDim)
        Column({ space: 2 }) {
          Text('远程麦克风 (WASAPI / USB/IP)')
            .fontSize(OV_FONT_LG)
            .fontWeight(FontWeight.Medium)
            .fontColor(StreamMenuColors.TextBright)
          Text(this.micDetail || (this.micActive ? '正在向主机传输麦克风音频' : '点击开关将本机麦克风透传到主机'))
            .fontSize(OV_FONT_SM)
            .fontColor(this.micActive ? StreamMenuColors.Success : StreamMenuColors.TextFaint)
            .maxLines(2)
            .textOverflow({ overflow: TextOverflow.Ellipsis })
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)
        .margin({ left: 8 })

        Toggle({ type: ToggleType.Switch, isOn: this.micActive })
          .selectedColor(StreamMenuColors.Success)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(42)
          .height(22)
          .onChange((isOn: boolean) => {
            if (isOn !== this.micActive) {
              this.handleToggleMicrophone();
            }
          })
      }
      .width('100%')
    }
    .width('100%')
    .padding(12)
    .cardStyle()

    // 常用快捷组合键 + 自定义快捷键
    this.ShortcutCard()

    // 虚拟自定义按键
    this.CustomKeyCard()

    // 虚拟手柄 & 体感助手 & 反劫持/USB驱动
    this.VirtualControllerCard()

    if (this.hasGyroscope) {
      this.GyroAssistCard()
    }

    if (this.keyInterceptorAvailable || this.hasUsbGamepad || this.hasConnectedGamepad) {
      Column({ space: 8 }) {
        if (this.keyInterceptorAvailable) {
          Row() {
            Image($r('app.media.ic_shield')).width(15).height(15).fillColor(StreamMenuColors.TextBright)
            Text(' 按键反劫持')
              .fontSize(OV_FONT_MD)
              .fontColor(StreamMenuColors.TextBright)
            Blank()
            Toggle({ type: ToggleType.Switch, isOn: this.keyInterceptorEnabledLocal })
              .selectedColor(StreamMenuColors.AccentBlue)
              .switchPointColor(StreamMenuColors.OnAccent)
              .width(40)
              .height(22)
              .onChange((isOn: boolean) => {
                const applied = this.callbacks.onToggleKeyInterceptor?.(isOn);
                if (applied !== undefined) {
                  this.keyInterceptorEnabledLocal = applied;
                }
              })
          }
          .width('100%')
        }
        if (this.hasConnectedGamepad) {
          Row() {
            Text('手柄鼠标模拟')
              .fontSize(OV_FONT_MD)
              .fontColor(StreamMenuColors.TextMedium)
            Blank()
            Text(this.isMouseEmulationActive ? '已开启 · 切换' : '已关闭 · 开启')
              .fontSize(OV_FONT_SM)
              .fontColor(StreamMenuColors.AccentBlueText)
          }
          .width('100%')
          .onClick(() => {
            this.callbacks.onToggleMouseEmulation?.();
            this.animateOut();
          })
        }
        if (this.hasUsbGamepad) {
          Row() {
            Text('USB 手柄驱动接管')
              .fontSize(OV_FONT_MD)
              .fontColor(StreamMenuColors.TextMedium)
            Blank()
            Text(this.isUsbDriverMode ? '已接管' : '强制接管 ›')
              .fontSize(OV_FONT_SM)
              .fontColor(this.isUsbDriverMode ? StreamMenuColors.Success : StreamMenuColors.AccentBlueText)
          }
          .width('100%')
          .onClick(() => {
            if (this.isUsbDriverMode) {
              ToastQueue.show({ message: '当前已是 USB 驱动模式', duration: 1800 });
            } else {
              this.showUsbDriverDialog();
            }
          })
        }
      }
      .width('100%')
      .padding(12)
      .cardStyle()
    }
  }

  @Builder
  TouchModePill(label: string, mode: string) {
    Text(label)
      .fontSize(OV_FONT_MD)
      .fontWeight(this.currentTouchMode === mode ? FontWeight.Bold : FontWeight.Medium)
      .fontColor(this.currentTouchMode === mode ? StreamMenuColors.OnAccent : StreamMenuColors.TextMedium)
      .textAlign(TextAlign.Center)
      .layoutWeight(1)
      .height(30)
      .borderRadius(9)
      .backgroundColor(this.currentTouchMode === mode ? StreamMenuColors.AccentBlue : Color.Transparent)
      .onClick(() => {
        if (this.currentTouchMode !== mode) {
          this.currentTouchMode = mode;
          this.callbacks.onTouchModeChanged(mode);
        }
      })
  }

  // ===========================================================================
  // Tab 3 — 连接 (CONNECTION)
  // ===========================================================================
  @Builder
  ConnectionTabContent() {
    // 性能覆盖层 & 网络质量警告 & HDR
    Column({ space: 8 }) {
      Row() {
        Image($r('app.media.ic_pulse')).width(15).height(15).fillColor(StreamMenuColors.TextBright)
        Text(' 性能监控浮层')
          .fontSize(OV_FONT_LG)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.TextBright)
        Blank()
        if (this.viewModel.overlayState.config.isLocked) {
          Text('解锁位置')
            .fontSize(OV_FONT_SM)
            .fontColor(StreamMenuColors.AccentBlueText)
            .padding({ left: 8, right: 8, top: 4, bottom: 4 })
            .borderRadius(8)
            .backgroundColor(StreamMenuColors.BlueSurface)
            .margin({ right: 8 })
            .onClick(() => {
              this.callbacks.onUnlockOverlay?.();
            })
        }
        Toggle({ type: ToggleType.Switch, isOn: this.showOverlayLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            if (isOn !== this.viewModel.showOverlay) {
              this.viewModel.toggleOverlay();
            }
            this.showOverlayLocal = this.viewModel.showOverlay;
          })
      }
      .width('100%')

      Row().width('100%').height(1).backgroundColor(StreamMenuColors.Divider)

      Row() {
        Column({ space: 2 }) {
          Text('网络质量警告')
            .fontSize(OV_FONT_MD)
            .fontColor(StreamMenuColors.TextBright)
          Text('丢包或弱网波动时在画面提示')
            .fontSize(OV_FONT_XS)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Toggle({ type: ToggleType.Switch, isOn: this.networkWarningsLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            this.networkWarningsLocal = isOn;
            this.callbacks.onToggleNetworkWarnings?.(isOn);
          })
      }
      .width('100%')

      Row().width('100%').height(1).backgroundColor(StreamMenuColors.Divider)

      Row() {
        Image($r('app.media.ic_sun')).width(15).height(15).fillColor(StreamMenuColors.AccentGold)
        Column({ space: 2 }) {
          Text('HDR 显示切换')
            .fontSize(OV_FONT_MD)
            .fontColor(StreamMenuColors.TextBright)
          Text(this.viewModel.actualHdr ? '当前状态：HDR 已开启 (Win+Alt+B)' : '当前状态：SDR (发送 Win+Alt+B)')
            .fontSize(OV_FONT_XS)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)
        .margin({ left: 8 })

        Text('切换')
          .fontSize(OV_FONT_SM)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.AccentBlueText)
          .padding({ left: 10, right: 10, top: 5, bottom: 5 })
          .borderRadius(10)
          .backgroundColor(StreamMenuColors.BlueSurface)
          .onClick(() => {
            if (this.callbacks.onToggleHdr) {
              this.callbacks.onToggleHdr();
            } else {
              this.sendKeys([VirtualKey.VK_LWIN, VirtualKey.VK_MENU, VirtualKey.VK_B]);
            }
            this.animateOut();
          })
      }
      .width('100%')
    }
    .width('100%')
    .padding(12)
    .cardStyle()

    // 码率与智能 ABR
    this.BitrateCard()

    // 音频振动
    this.AudioVibrationCard()

    // Sunshine 超级指令
    if (this.superCmds.length > 0) {
      this.SuperCmdCard()
    }
  }

  // ===========================================================================
  // Tab 4 — 会话 (SESSION)
  // ===========================================================================
  @Builder
  SessionTabContent() {
    // 串流内双向文件传输
    Column({ space: 8 }) {
      Row() {
        Image($r('app.media.ic_save_rounded'))
          .width(16)
          .height(16)
          .fillColor(StreamMenuColors.AccentBlueText)
        Column({ space: 2 }) {
          Text('文件传输（上传 / 从电脑下载）')
            .fontSize(OV_FONT_LG)
            .fontWeight(FontWeight.Medium)
            .fontColor(StreamMenuColors.TextBright)
          Text('不断开当前串流，直接浏览电脑目录下载文件或发送文件')
            .fontSize(OV_FONT_SM)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)
        .margin({ left: 8 })

        Text('打开 ›')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Bold)
          .fontColor(StreamMenuColors.OnAccent)
          .padding({ left: 12, right: 12, top: 7, bottom: 7 })
          .borderRadius(12)
          .backgroundColor(StreamMenuColors.AccentBlue)
          .onClick(() => {
            this.callbacks.onOpenInStreamTransfer?.();
            this.animateOut();
          })
      }
      .width('100%')
    }
    .width('100%')
    .padding(12)
    .cardStyle()

    // 锁屏自动解锁
    Column({ space: 8 }) {
      Row() {
        Image($r('app.media.ic_lock_key_open'))
          .width(16)
          .height(16)
          .fillColor(StreamMenuColors.AccentGold)
        Column({ space: 2 }) {
          Text('锁屏自动解锁')
            .fontSize(OV_FONT_LG)
            .fontWeight(FontWeight.Medium)
            .fontColor(StreamMenuColors.TextBright)
          Text(this.hasAutoUnlockCredential
            ? '已为当前主机保存解锁凭据，点击立即解锁锁屏'
            : '请先在主机详情/设置中配置解锁密码或 PIN')
            .fontSize(OV_FONT_SM)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)
        .margin({ left: 8 })

        Text(this.isTriggeringUnlock ? '解锁中...' : '触发解锁')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Bold)
          .fontColor(StreamMenuColors.OnAccent)
          .padding({ left: 12, right: 12, top: 7, bottom: 7 })
          .borderRadius(12)
          .backgroundColor(StreamMenuColors.AccentBlue)
          .opacity(this.isTriggeringUnlock ? 0.6 : 1.0)
          .onClick(async () => {
            if (this.isTriggeringUnlock || !this.callbacks.onTriggerAutoUnlock) return;
            this.isTriggeringUnlock = true;
            try {
              await this.callbacks.onTriggerAutoUnlock();
            } finally {
              this.isTriggeringUnlock = false;
            }
          })
      }
      .width('100%')
    }
    .width('100%')
    .padding(12)
    .cardStyle()

    // 后台保活 & Auto PiP
    Column({ space: 8 }) {
      Row() {
        Column({ space: 2 }) {
          Text('后台保活')
            .fontSize(OV_FONT_MD)
            .fontColor(StreamMenuColors.TextBright)
          Text('切换应用时保持串流连接不中断')
            .fontSize(OV_FONT_XS)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Toggle({ type: ToggleType.Switch, isOn: this.backgroundTaskLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            this.backgroundTaskLocal = isOn;
            this.callbacks.onToggleBackgroundTask?.(isOn);
          })
      }
      .width('100%')

      Row().width('100%').height(1).backgroundColor(StreamMenuColors.Divider)

      Row() {
        Column({ space: 2 }) {
          Text('自动画中画 (Auto PiP)')
            .fontSize(OV_FONT_MD)
            .fontColor(StreamMenuColors.TextBright)
          Text('返回桌面时自动缩为悬浮小窗继续观看')
            .fontSize(OV_FONT_XS)
            .fontColor(StreamMenuColors.TextFaint)
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Toggle({ type: ToggleType.Switch, isOn: this.autoPipLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            this.autoPipLocal = isOn;
            this.callbacks.onToggleAutoPip?.(isOn);
          })
      }
      .width('100%')
    }
    .width('100%')
    .padding(12)
    .cardStyle()

    // 会话底部动作：断开连接 & 退出应用
    Column({ space: 8 }) {
      Button('断开连接（主机继续运行）')
        .width('100%')
        .height(42)
        .fontSize(OV_FONT_MD)
        .fontWeight(FontWeight.Medium)
        .fontColor('#94B7FF')
        .backgroundColor('#20365A')
        .border({ width: 1, color: '#4494B7FF' })
        .borderRadius(11)
        .onClick(() => {
          this.callbacks.onDisconnect();
          this.callbacks.onClose?.();
        })

      Button('退出应用（关闭主机当前会话）')
        .width('100%')
        .height(42)
        .fontSize(OV_FONT_MD)
        .fontWeight(FontWeight.Bold)
        .fontColor('#FF949A')
        .backgroundColor('#47212C')
        .border({ width: 1, color: '#66FF949A' })
        .borderRadius(11)
        .onClick(() => {
          this.callbacks.onQuitGame();
          this.callbacks.onClose?.();
        })
    }
    .width('100%')
    .padding({ top: 4 })
  }

  // ===========================================================================
  // 复用子卡片（快捷键 / 自定义按键 / 虚拟手柄 / 体感 / 码率 / 音频振动 / 超级指令）
  // ===========================================================================
  @Builder
  ShortcutCard() {
    Column({ space: 8 }) {
      Row() {
        Image($r('app.media.ic_lightning')).width(15).height(15).fillColor(StreamMenuColors.TextBright)
        Text(' 快捷键')
          .fontSize(OV_FONT_LG)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.TextBright)
        Blank()
        Text(this.isEditMode ? '✓' : '✎')
          .fontSize(12)
          .fontColor(this.isEditMode ? StreamMenuColors.Success : StreamMenuColors.TextBright)
          .fontWeight(FontWeight.Bold)
          .width(24)
          .height(24)
          .textAlign(TextAlign.Center)
          .borderRadius(12)
          .backgroundColor(this.isEditMode ? StreamMenuColors.SuccessSurface : StreamMenuColors.BlueSurface)
          .margin({ right: 6 })
          .onClick(() => { this.isEditMode = !this.isEditMode; })
        Text('＋')
          .fontSize(14)
          .fontColor(StreamMenuColors.TextBright)
          .fontWeight(FontWeight.Bold)
          .width(24)
          .height(24)
          .textAlign(TextAlign.Center)
          .borderRadius(12)
          .backgroundColor(StreamMenuColors.BlueSurface)
          .onClick(() => this.showAddShortcutMenu())
      }
      .width('100%')

      // 内置常用组合键
      Flex({ wrap: FlexWrap.Wrap, justifyContent: FlexAlign.Start }) {
        ForEach(BUILTIN_SHORTCUTS, (item: BuiltinShortcutItem) => {
          Text(item.label)
            .fontSize(OV_FONT_SM)
            .fontWeight(FontWeight.Medium)
            .fontColor(StreamMenuColors.TextBright)
            .padding({ left: 10, right: 10, top: 5, bottom: 5 })
            .borderRadius(12)
            .backgroundColor(StreamMenuColors.Control)
            .border({ width: 1, color: StreamMenuColors.Border })
            .margin({ right: 6, bottom: 6 })
            .onClick(() => {
              this.sendKeys(item.keys);
              this.animateOut();
            })
        }, (item: BuiltinShortcutItem) => item.label)
      }
      .width('100%')

      if (this.shortcuts.length > 0) {
        Row().width('100%').height(1).backgroundColor(StreamMenuColors.Divider)
        Flex({ wrap: FlexWrap.Wrap, justifyContent: FlexAlign.Start }) {
          ForEach(this.shortcuts, (shortcut: Shortcut) => {
            this.ShortcutPill(shortcut)
          }, (shortcut: Shortcut) => shortcut.id)
        }
        .width('100%')
      }
    }
    .width('100%')
    .padding(12)
    .cardStyle()
  }

  @Builder
  ShortcutPill(shortcut: Shortcut) {
    Stack({ alignContent: Alignment.TopEnd }) {
      Row() {
        if (shortcut.icon) {
          Text(shortcut.icon).fontSize(OV_FONT_SM).margin({ right: 4 })
        }
        Text(shortcut.name).fontSize(OV_FONT_SM).fontColor(StreamMenuColors.TextBright)
      }
      .height(26)
      .alignItems(VerticalAlign.Center)
      .padding({ left: 10, right: this.isEditMode ? 14 : 10 })
      .backgroundColor(this.shortcutSurfaceColor(shortcut.color || '#9DABB2'))
      .border({
        width: this.isEditMode && this.dragOverIndex === this.shortcuts.indexOf(shortcut) ? 2 : 1,
        color: this.isEditMode && this.dragOverIndex === this.shortcuts.indexOf(shortcut)
          ? StreamMenuColors.Success
          : this.shortcutBorderColor(shortcut.color || '#9DABB2')
      })
      .borderRadius(12)

      if (this.isEditMode) {
        Text('×')
          .fontSize(10)
          .fontColor('#FFF')
          .fontWeight(FontWeight.Bold)
          .width(15)
          .height(15)
          .textAlign(TextAlign.Center)
          .backgroundColor('#EF4444')
          .borderRadius(8)
          .offset({ x: 4, y: -4 })
          .onClick(async () => {
            await this.shortcutManager.deleteShortcut(shortcut.id);
            this.shortcuts = this.shortcutManager.getShortcuts();
            this.callbacks.onDeleteShortcut?.(shortcut);
          })
      }
    }
    .margin({ right: 6, bottom: 6 })
    .onClick(() => {
      if (this.isEditMode || this.dragFromIndex >= 0) return;
      this.sendShortcut(shortcut);
      this.animateOut();
    })
    .gesture(
      LongPressGesture({ duration: 500 })
        .onAction(() => {
          if (this.isEditMode || this.dragFromIndex >= 0) return;
          this.callbacks.onEditShortcut?.(shortcut);
        })
    )
  }

  @Builder
  CustomKeyCard() {
    Column({ space: 8 }) {
      Row() {
        Image($r('app.media.ic_crown')).width(14).height(14).fillColor(StreamMenuColors.AccentGold)
        Text(' 自定义虚拟按键')
          .fontSize(OV_FONT_LG)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.TextBright)
        Blank()
        Toggle({ type: ToggleType.Switch, isOn: this.showCustomKeysLocal })
          .selectedColor(StreamMenuColors.AccentPink)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            if (isOn !== this.showCustomKeysLocal) {
              this.showCustomKeysLocal = isOn;
              this.callbacks.onToggleCustomKeys?.();
            }
          })
      }
      .width('100%')

      if (this.customKeyProfileNames.length > 1) {
        Scroll() {
          Row({ space: 6 }) {
            ForEach(this.customKeyProfileNames, (name: string) => {
              Text(name)
                .fontSize(OV_FONT_SM)
                .fontWeight(name === this.customKeyActiveProfile ? FontWeight.Bold : FontWeight.Medium)
                .fontColor(name === this.customKeyActiveProfile ? StreamMenuColors.OnAccent : StreamMenuColors.TextMedium)
                .padding({ left: 10, right: 10, top: 4, bottom: 4 })
                .borderRadius(10)
                .backgroundColor(name === this.customKeyActiveProfile ? StreamMenuColors.AccentBlue : StreamMenuColors.Control)
                .onClick(() => {
                  if (name !== this.customKeyActiveProfile) {
                    this.customKeyActiveProfile = name;
                    this.callbacks.onSwitchCustomKeyProfile?.(name);
                  }
                })
            }, (name: string) => name)
          }
        }
        .scrollable(ScrollDirection.Horizontal)
        .scrollBar(BarState.Off)
        .width('100%')
      }

      Row({ space: 8 }) {
        Text('编辑布局')
          .fontSize(OV_FONT_SM)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.AccentPinkText)
          .textAlign(TextAlign.Center)
          .layoutWeight(1)
          .padding({ top: 6, bottom: 6 })
          .borderRadius(10)
          .backgroundColor(StreamMenuColors.PinkSurface)
          .onClick(() => {
            this.callbacks.onEditCustomKeys?.();
            this.animateOut();
          })
        Text('导出')
          .fontSize(OV_FONT_SM)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.AccentBlueText)
          .textAlign(TextAlign.Center)
          .layoutWeight(1)
          .padding({ top: 6, bottom: 6 })
          .borderRadius(10)
          .backgroundColor(StreamMenuColors.BlueSurface)
          .onClick(() => {
            this.callbacks.onExportCustomKeys?.();
            this.animateOut();
          })
        Text('导入')
          .fontSize(OV_FONT_SM)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.AccentBlueText)
          .textAlign(TextAlign.Center)
          .layoutWeight(1)
          .padding({ top: 6, bottom: 6 })
          .borderRadius(10)
          .backgroundColor(StreamMenuColors.BlueSurface)
          .onClick(() => {
            this.callbacks.onImportCustomKeys?.();
            this.animateOut();
          })
      }
      .width('100%')
    }
    .width('100%')
    .padding(12)
    .cardStyle()
  }

  @Builder
  VirtualControllerCard() {
    Column({ space: 8 }) {
      Row() {
        Image($r('app.media.ic_game_controller')).width(15).height(15).fillColor(StreamMenuColors.TextBright)
        Text(' 虚拟手柄')
          .fontSize(OV_FONT_LG)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.TextBright)
        Blank()
        Toggle({ type: ToggleType.Switch, isOn: this.showControllerLocal })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            if (isOn !== this.viewModel.showController) {
              this.viewModel.toggleController();
            }
            this.showControllerLocal = this.viewModel.showController;
          })
      }
      .width('100%')

      if (this.showControllerLocal) {
        Row() {
          Text('触摸穿透').fontSize(OV_FONT_MD).fontColor(StreamMenuColors.TextMedium)
          Blank()
          Toggle({ type: ToggleType.Switch, isOn: this.touchPassthroughLocal })
            .selectedColor(StreamMenuColors.AccentBlue)
            .switchPointColor(StreamMenuColors.OnAccent)
            .width(36)
            .height(20)
            .onChange((isOn: boolean) => {
              this.touchPassthroughLocal = isOn;
              this.callbacks.onTouchPassthroughChange?.(isOn);
            })
        }
        .width('100%')

        Column({ space: 2 }) {
          Row() {
            Text('透明度').fontSize(OV_FONT_SM).fontColor(StreamMenuColors.TextMedium)
            Blank()
            Text(`${Math.round(this.controllerOpacityLocal * 100)}%`)
              .fontSize(OV_FONT_SM)
              .fontColor(StreamMenuColors.AccentBlueText)
          }
          .width('100%')
          Slider({
            value: this.controllerOpacityLocal * 100,
            min: 20,
            max: 100,
            step: 5,
            style: SliderStyle.OutSet
          })
            .width('100%')
            .blockColor(StreamMenuColors.AccentBlue)
            .trackColor(StreamMenuColors.Track)
            .selectedColor(StreamMenuColors.AccentBlue)
            .sliderInteractionMode(SliderInteraction.SLIDE_ONLY)
            .onChange((value: number) => {
              this.controllerOpacityLocal = value / 100;
              this.callbacks.onControllerOpacityChange?.(this.controllerOpacityLocal);
            })
        }
        .width('100%')

        Column({ space: 2 }) {
          Row() {
            Text('大小').fontSize(OV_FONT_SM).fontColor(StreamMenuColors.TextMedium)
            Blank()
            Text(`${Math.round(this.controllerScaleLocal * 100)}%`)
              .fontSize(OV_FONT_SM)
              .fontColor(StreamMenuColors.AccentBlueText)
          }
          .width('100%')
          Slider({
            value: this.controllerScaleLocal * 100,
            min: 50,
            max: 200,
            step: 10,
            style: SliderStyle.OutSet
          })
            .width('100%')
            .blockColor(StreamMenuColors.AccentBlue)
            .trackColor(StreamMenuColors.Track)
            .selectedColor(StreamMenuColors.AccentBlue)
            .sliderInteractionMode(SliderInteraction.SLIDE_ONLY)
            .onChange((value: number) => {
              this.controllerScaleLocal = Math.round(value) / 100;
              this.callbacks.onControllerScaleChange?.(this.controllerScaleLocal);
            })
        }
        .width('100%')

        Row({ space: 8 }) {
          Button('编辑手柄位置')
            .layoutWeight(1)
            .height(34)
            .fontSize(OV_FONT_SM)
            .fontColor(StreamMenuColors.AccentBlueText)
            .backgroundColor(StreamMenuColors.BlueSurface)
            .border({ width: 1, color: StreamMenuColors.BlueBorder })
            .borderRadius(9)
            .onClick(() => {
              this.callbacks.onEditGamepadPosition?.();
              this.animateOut();
            })

          Button('重置手柄位置')
            .layoutWeight(1)
            .height(34)
            .fontSize(OV_FONT_SM)
            .fontColor(StreamMenuColors.TextMedium)
            .backgroundColor(StreamMenuColors.Control)
            .border({ width: 1, color: StreamMenuColors.Border })
            .borderRadius(9)
            .onClick(() => {
              this.callbacks.onResetGamepadPosition?.();
            })
        }
        .width('100%')
        .padding({ top: 4 })
      }
    }
    .width('100%')
    .padding(12)
    .cardStyle()
  }

  @Builder
  GyroAssistCard() {
    Column({ space: 8 }) {
      Row() {
        Image($r('app.media.ic_game_controller')).width(15).height(15).fillColor(StreamMenuColors.TextBright)
        Text(' 体感助手 (陀螺仪)')
          .fontSize(OV_FONT_LG)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.TextBright)
        Blank()
        Toggle({ type: ToggleType.Switch, isOn: this.gyroEnabled })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            this.gyroEnabled = isOn;
            GyroAssistService.getInstance().setEnabled(isOn);
            this.saveGyroSetting(SettingsKeys.GYRO_ASSIST_ENABLED, isOn);
          })
      }
      .width('100%')

      if (this.gyroEnabled) {
        Column({ space: 2 }) {
          Row() {
            Text('灵敏度').fontSize(OV_FONT_SM).fontColor(StreamMenuColors.TextMedium)
            Blank()
            Text(`${this.gyroSensitivity.toFixed(1)}x`).fontSize(OV_FONT_SM).fontColor(StreamMenuColors.AccentBlueText)
          }
          .width('100%')
          Slider({
            value: this.gyroSensitivity,
            min: GYRO_SENSITIVITY_MIN,
            max: GYRO_SENSITIVITY_MAX,
            step: 0.1,
            style: SliderStyle.OutSet
          })
            .width('100%')
            .blockColor(StreamMenuColors.AccentBlue)
            .trackColor(StreamMenuColors.Track)
            .selectedColor(StreamMenuColors.AccentBlue)
            .sliderInteractionMode(SliderInteraction.SLIDE_ONLY)
            .onChange((value: number, mode: SliderChangeMode) => {
              this.gyroSensitivity = Math.round(value * 10) / 10;
              GyroAssistService.getInstance().setSensitivity(this.gyroSensitivity);
              if (mode === SliderChangeMode.End || mode === SliderChangeMode.Click) {
                this.saveGyroSetting(SettingsKeys.GYRO_SENSITIVITY, this.gyroSensitivity);
              }
            })
        }
        .width('100%')

        Row({ space: 8 }) {
          this.ActivationButton('始终', GYRO_ACTIVATION_ALWAYS)
          this.ActivationButton('LT', GYRO_ACTIVATION_LT)
          this.ActivationButton('RT', GYRO_ACTIVATION_RT)
        }
        .width('100%')
        .justifyContent(FlexAlign.Center)
      }
    }
    .width('100%')
    .padding(12)
    .cardStyle()
  }

  @Builder
  ActivationButton(label: string, key: number) {
    Text(label)
      .fontSize(OV_FONT_SM)
      .fontWeight(this.gyroActivationKey === key ? FontWeight.Bold : FontWeight.Normal)
      .fontColor(this.gyroActivationKey === key ? StreamMenuColors.TextBright : StreamMenuColors.TextDim)
      .padding({ left: 14, right: 14, top: 5, bottom: 5 })
      .borderRadius(10)
      .backgroundColor(this.gyroActivationKey === key ? StreamMenuColors.SelectedSurface : StreamMenuColors.Control)
      .border({ width: 1, color: this.gyroActivationKey === key ? StreamMenuColors.AccentBlue : StreamMenuColors.Border })
      .onClick(() => {
        this.gyroActivationKey = key;
        GyroAssistService.getInstance().setActivationKey(key);
        this.saveGyroSetting(SettingsKeys.GYRO_ACTIVATION_KEY, key);
      })
  }

  @Builder
  BitrateCard() {
    Column({ space: 6 }) {
      Row() {
        Image($r('app.media.ic_chart_bar')).width(15).height(15).fillColor(StreamMenuColors.TextBright)
        Text(' 实时码率')
          .fontSize(OV_FONT_LG)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.TextBright)
        Blank()
        Text(this.formatBitrate(this.currentBitrate))
          .fontSize(OV_FONT_MD)
          .fontColor(StreamMenuColors.AccentPinkText)
          .fontWeight(FontWeight.Bold)
      }
      .width('100%')

      Row() {
        Text('智能自适应码率 (ABR)')
          .fontSize(OV_FONT_MD)
          .fontColor(StreamMenuColors.TextMedium)
        Blank()
        Toggle({ type: ToggleType.Switch, isOn: this.abrEnabled })
          .selectedColor(StreamMenuColors.AccentBlue)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            this.handleToggleAbr(isOn).catch(() => {});
          })
      }
      .width('100%')

      if (!this.abrEnabled) {
        Slider({
          value: this.bitrateSliderValue,
          min: 0,
          max: 1995,
          step: 1,
          style: SliderStyle.OutSet
        })
          .width('100%')
          .blockColor(StreamMenuColors.AccentPink)
          .trackColor(StreamMenuColors.Track)
          .selectedColor(StreamMenuColors.AccentPink)
          .sliderInteractionMode(SliderInteraction.SLIDE_ONLY)
          .onChange((value: number, mode: SliderChangeMode) => {
            this.bitrateSliderValue = value;
            if (mode === SliderChangeMode.End || mode === SliderChangeMode.Click) {
              this.applyBitrateChange();
            }
          })

        Row() {
          Text('0.5 Mbps').fontSize(OV_FONT_XS).fontColor(StreamMenuColors.TextDim)
          Blank()
          Text(this.isAdjustingBitrate ? '调整中...' : this.formatBitrate(this.sliderValueToBitrate(this.bitrateSliderValue)))
            .fontSize(OV_FONT_SM)
            .fontColor(StreamMenuColors.AccentPinkText)
            .fontWeight(FontWeight.Bold)
          Blank()
          Text('200 Mbps').fontSize(OV_FONT_XS).fontColor(StreamMenuColors.TextDim)
        }
        .width('100%')
      }
    }
    .width('100%')
    .padding(12)
    .cardStyle()
  }

  @Builder
  AudioVibrationCard() {
    Column({ space: 6 }) {
      Row() {
        Image($r('app.media.ic_pulse')).width(15).height(15).fillColor(StreamMenuColors.TextBright)
        Text(' 音频振动')
          .fontSize(OV_FONT_LG)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.TextBright)
        Blank()
        Toggle({ type: ToggleType.Switch, isOn: this.audioVibrationEnabled })
          .selectedColor(StreamMenuColors.AccentPink)
          .switchPointColor(StreamMenuColors.OnAccent)
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            this.audioVibrationEnabled = isOn;
            this.applyAudioVibrationSettings(true);
          })
      }
      .width('100%')

      if (this.audioVibrationEnabled) {
        Row({ space: 8 }) {
          this.AudioVibrationSceneButton('游戏', '游戏/电影')
          this.AudioVibrationSceneButton('音乐', '音乐/节奏')
        }
        .width('100%')

        Row() {
          Text('强度').fontSize(OV_FONT_SM).fontColor(StreamMenuColors.TextMedium)
          Blank()
          Text(`${this.audioVibrationStrength}%`).fontSize(OV_FONT_SM).fontColor(StreamMenuColors.AccentPinkText)
        }
        .width('100%')

        Slider({
          value: this.audioVibrationStrength,
          min: 10,
          max: 100,
          step: 5,
          style: SliderStyle.OutSet
        })
          .width('100%')
          .blockColor(StreamMenuColors.AccentPink)
          .trackColor(StreamMenuColors.Track)
          .selectedColor(StreamMenuColors.AccentPink)
          .sliderInteractionMode(SliderInteraction.SLIDE_ONLY)
          .onChange((value: number, mode: SliderChangeMode) => {
            this.audioVibrationStrength = Math.max(10, Math.min(100, Math.round(value / 5) * 5));
            const persist = mode === SliderChangeMode.End || mode === SliderChangeMode.Click;
            this.applyAudioVibrationSettings(persist);
          })
      }
    }
    .width('100%')
    .padding(12)
    .cardStyle()
  }

  @Builder
  AudioVibrationSceneButton(label: string, sceneMode: string) {
    Text(label)
      .fontSize(OV_FONT_SM)
      .fontWeight(this.audioVibrationSceneMode === sceneMode ? FontWeight.Bold : FontWeight.Normal)
      .fontColor(this.audioVibrationSceneMode === sceneMode ? StreamMenuColors.TextBright : StreamMenuColors.TextDim)
      .textAlign(TextAlign.Center)
      .layoutWeight(1)
      .padding({ top: 6, bottom: 6 })
      .borderRadius(10)
      .backgroundColor(this.audioVibrationSceneMode === sceneMode ? StreamMenuColors.SelectedSurface : StreamMenuColors.Control)
      .border({ width: 1, color: this.audioVibrationSceneMode === sceneMode ? StreamMenuColors.AccentBlue : StreamMenuColors.Border })
      .onClick(() => {
        if (this.audioVibrationSceneMode === sceneMode) return;
        this.audioVibrationSceneMode = sceneMode;
        this.applyAudioVibrationSettings(true);
      })
  }

  @Builder
  SuperCmdCard() {
    Column({ space: 6 }) {
      Row() {
        Image($r('app.media.ic_crosshair')).width(15).height(15).fillColor(StreamMenuColors.TextBright)
        Text(' 服务端预设指令')
          .fontSize(OV_FONT_LG)
          .fontWeight(FontWeight.Medium)
          .fontColor(StreamMenuColors.TextBright)
      }
      .width('100%')

      Flex({ wrap: FlexWrap.Wrap, justifyContent: FlexAlign.Start }) {
        ForEach(this.superCmds, (cmd: SuperCmd) => {
          Text(cmd.name)
            .fontSize(OV_FONT_SM)
            .fontColor(StreamMenuColors.TextBright)
            .padding({ left: 10, right: 10, top: 6, bottom: 6 })
            .borderRadius(12)
            .backgroundColor(StreamMenuColors.Control)
            .border({ width: 1, color: StreamMenuColors.Border })
            .margin({ right: 6, bottom: 6 })
            .onClick(() => {
              this.callbacks.onSendSuperCmd?.(cmd.id);
              this.animateOut();
            })
        }, (cmd: SuperCmd) => cmd.id)
      }
      .width('100%')
    }
    .width('100%')
    .padding(12)
    .cardStyle()
  }
}
