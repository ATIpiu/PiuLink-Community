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
 * 串流控制抽屉菜单 — V2 Pearl Mist Dark Glass
 * 4 顶部快捷磁贴 + 4 标签页（屏幕 / 输入 / 连接 / 会话）+ 折叠多屏 + 3 卡 HUD 可视预览 + 内联「?」帮助弹层
 */
import { display, promptAction } from '@kit.ArkUI';
import { deviceInfo } from '@kit.BasicServicesKit';
import { StreamViewModel, TouchMode } from '../../viewmodel/StreamViewModel';
import { VirtualKey, sendShortcutKeys } from '../../service/customkey/CustomKeyTypes';
import { CustomKeyStore } from '../../service/customkey/CustomKeyStore';
import {
  VirtualControlPresetStore,
  VirtualControlPresetRecord,
  parseGamepadPresetData,
  parseKeysPresetData
} from '../../service/VirtualControlPresetStore';
import {
  CameraLookMode,
  cameraLookModeLabel
} from '../RightCameraLookZone';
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
  GYRO_SENSITIVITY_MAX,
  GYRO_TARGET_RIGHT_STICK,
  GYRO_TARGET_MOUSE,
  GYRO_TARGET_PREF_KEY
} from '../../service/input/GyroAssistService';
import { SettingsKeys } from '../../service/SettingsService';
import { PreferencesUtil } from '../../utils/PreferencesUtil';
import { DeviceSensorService } from '../../service/input/DeviceSensorService';
import { ToastQueue } from '../../utils/ToastQueue';
import { TOUCH_MODE_MENU_OPTIONS } from '../TouchModeMenuOptions';
import {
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

/** 内联「?」帮助说明文档 */
interface HelpDoc {
  title: string;
  body: string;
  tip: string;
}

/** Pearl Mist Dark Glass V2 调色板 */
interface PearlGlassPalette {
  DrawerBg: string;
  DrawerBorder: string;
  CardBg: string;
  CardBorder: string;
  InsetBg: string;
  InsetBorder: string;
  Glacier: string;
  GlacierDark: string;
  GlacierSoftBg: string;
  GlacierSoftBorder: string;
  GlacierText: string;
  Mint: string;
  SwitchOn: string;
  Emerald: string;
  EmeraldBg: string;
  EmeraldBorder: string;
  CoralBg: string;
  CoralBorder: string;
  CoralText: string;
  Gold: string;
  TextBright: string;
  TextMedium: string;
  TextMuted: string;
  Divider: string;
  Track: string;
  HelpBg: string;
  HelpBorder: string;
  OverlayBackdrop: string;
  HelpModalBg: string;
  RecDot: string;
}

const PG: PearlGlassPalette = {
  DrawerBg: '#EE101E22',
  DrawerBorder: '#24FFFFFF',
  CardBg: '#CC16222B',
  CardBorder: '#1AFFFFFF',
  InsetBg: '#99081013',
  InsetBorder: '#14FFFFFF',
  Glacier: '#8EC5D0',
  GlacierDark: '#0D2024',
  GlacierSoftBg: '#298EC5D0',
  GlacierSoftBorder: '#7A8EC5D0',
  GlacierText: '#AEE3EC',
  Mint: '#9AD8CA',
  SwitchOn: '#5BB8A9',
  Emerald: '#34D399',
  EmeraldBg: '#2634D399',
  EmeraldBorder: '#4034D399',
  CoralBg: '#2ECF5F55',
  CoralBorder: '#5CF87171',
  CoralText: '#FCA5A5',
  Gold: '#FBBF24',
  TextBright: '#EDF5F3',
  TextMedium: '#9AB3B7',
  TextMuted: '#7F979B',
  Divider: '#12FFFFFF',
  Track: '#22FFFFFF',
  HelpBg: '#14FFFFFF',
  HelpBorder: '#26FFFFFF',
  OverlayBackdrop: '#99060D10',
  HelpModalBg: '#F513252B',
  RecDot: '#FB7185'
};

function getHelpDoc(key: string): HelpDoc | null {
  switch (key) {
    case 'displayMode':
      return {
        title: '显示模式（互斥三态）',
        body: '• 物理屏：直接采集主机实体显示器。\n• 超级屏：自动熄灭主机实体屏，以客户端最佳分辨率创建独立虚拟桌面，适合远程办公与隐私保护。\n• 附加屏：保留主机实体屏的同时新增一块扩展虚拟屏，互不干扰。',
        tip: '推荐：外出远控选「超级屏」，省电且不暴露电脑画面。'
      };
    case 'codec':
      return {
        title: '解码方式（编码器偏好）',
        body: '• 自动：优先协商双方硬件支持的最优格式。\n• AV1：同等码率下画质最清晰、最省流量（需较新显卡与设备硬解）。\n• HEVC (H.265)：兼容性好、支持 10bit HDR。\n• H.264：延迟极低、老设备兼容性最佳。',
        tip: '提示：切换后会自动保存偏好，下次协商或重连串流时立即生效。'
      };
    case 'privacy':
      return {
        title: '隐私屏（熄灭主机屏）',
        body: '串流期间关闭被控电脑的物理显示器输出，防止旁边有人看到你的操作；断开串流时自动恢复亮屏。',
        tip: '提示：物理屏和超级屏模式下均可独立开启。'
      };
    case 'panZoom':
      return {
        title: '画面缩放与平移',
        body: '开启后可通过双指捏合放大远程画面细节，并单指拖动平移视野；点击「重置缩放」可一键还原。',
        tip: '适合在小屏手机上查看高分辨率桌面文字或精细 UI。'
      };
    case 'overlayUi':
      return {
        title: '界面浮层显示控制',
        body: '• 自动变暗：几秒无操作后悬浮球与快捷栏自动半透明，不遮挡视野。\n• 左悬浮球 / 右快捷栏：点暗即可彻底隐藏，随时可用系统返回手势重新打开本菜单。',
        tip: '正向开关：亮起代表显示/开启，状态一目了然。'
      };
    case 'touchMode':
      return {
        title: '触控板模式 vs 直接点击',
        body: '• 直接点击：手指点哪里就点哪里，长按等于右键，最接近平板原生体验。\n• 触控板模式：全屏变身为笔记本触摸板，单指滑光标、轻点左键、双指轻点右键，适合精准点小按钮。',
        tip: '随时可在顶部快捷栏「直触 / 触控板」一键来回切换。'
      };
    case 'localCursor':
      return {
        title: '低延迟本地光标',
        body: '在本地端直接渲染鼠标指针，消除网络往返带来的指针拖尾感，让办公移动鼠标像本地电脑一样跟手。',
        tip: '玩 FPS 等锁定视角的 3D 游戏时建议关闭。'
      };
    case 'gameLook':
      return {
        title: '3D 游戏视角（相对锁鼠）',
        body: '将单指滑动转换为 3D 游戏的相对鼠标增量与视角旋转，避免指针撞到屏幕边缘转不动。',
        tip: '桌面办公时关闭，进入第一/第三人称 3D 游戏时开启。'
      };
    case 'gamepad':
      return {
        title: '虚拟手柄覆盖层',
        body: '在画面上叠加透明 Xbox/DS5 风格虚拟按键，支持调节透明度、大小、自由拖拽位置与一键重置。',
        tip: '接上实体蓝牙或 USB 手柄时可关闭此开关保持画面纯净。'
      };
    case 'quickInput':
      return {
        title: '快捷开关与麦克风回传',
        body: '• 底部栏：在画面底端独立停靠常用快捷键栏，零遮挡桌面。\n• WASD：左下角虚拟方向摇杆，支持自定义位置与大小。\n• 麦克风：将本机麦克风声音实时传到远端电脑虚拟麦克风。',
        tip: '亮起代表当前已开启，点一下即可即时热切换。'
      };
    case 'hud':
      return {
        title: '性能浮层 (HUD) 三档说明',
        body: '• 关闭：画面零遮挡。\n• 简洁：仅左上角 1 行显示 FPS、延迟与码率。\n• 详细 · REC：展示主机编码、客户端解码、渲染耗时与抖动，并自动每秒写入本地诊断日志。',
        tip: '排查卡顿时切到「详细 · REC」跑 10 秒，再去上传日志最有效。'
      };
    case 'bitrate':
      return {
        title: '动态码率与预设上限',
        body: '「自动」开启智能自适应码率 (ABR)，会根据实时网络抖动与丢包动态调节码率；也可以点选 15M / 35M / 80M 或拖动滑块锁定固定码率。',
        tip: '局域网 2K/4K 建议 35M–80M 或自动；公网 4G/5G 建议自动或 15M。'
      };
    case 'netWarn':
      return {
        title: '连接质量提醒',
        body: '当检测到高丢包或高延迟波动时，在画面边缘给出轻量提示，帮助你判断是网络波动还是主机负载问题。',
        tip: '如果觉得打扰可以关闭，不影响后台自动抗抖动。'
      };
    case 'holdQuality':
      return {
        title: '丢包优先保画质',
        body: '弱网出现短时偶发丢包时，优先保持文字锐度不骤降码率，避免看代码或文档时画面突然发糊。',
        tip: '远程办公强烈推荐开启。'
      };
    case 'pip':
      return {
        title: '自动画中画 (Auto PiP)',
        body: '切回桌面或回复消息时，串流画面自动缩成悬浮小窗继续保持连接，切回来秒恢复。',
        tip: '配合后台保活一起使用体验最佳。'
      };
    case 'bgKeep':
      return {
        title: '后台保活',
        body: '切到后台后保持串流网络连接与音频会话不中断，方便临时切应用查资料或回消息。',
        tip: '长时间离开时建议断开连接以节省电量与流量。'
      };
    case 'lockDisc':
      return {
        title: '断开后锁定主机',
        body: '当你主动结束本次串流时，自动锁定远端电脑屏幕（相当于 Win+L），保护你的桌面隐私。',
        tip: '离开办公室或公共场所远程用完电脑时非常安心。'
      };
    default:
      return null;
  }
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
  onToggleHostScreenOff?: (off: boolean) => Promise<boolean>;
  onToggleLockOnDisconnect?: (enabled: boolean) => Promise<boolean>;
  onHudModeChanged?: (mode: string) => void;
  onToggleSuperScreen?: (enter: boolean) => Promise<boolean>;
  onRefreshDisplays?: () => Promise<StreamDisplayItem[]>;
  onSwitchCaptureDisplay?: (outputId: string, label: string) => Promise<boolean>;
  onExtendVirtualDisplay?: () => Promise<boolean>;
  onCloseVirtualExtension?: () => Promise<boolean>;
  onTouchpadSensitivityChange?: (sensitivity: number) => void;
  onToggleLocalCursor?: (show: boolean) => void;
  onCursorScaleChange?: (scalePercent: number) => void;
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
  onToggleCameraLookZone?: (enabled: boolean) => void;
  onEditCameraLookZone?: () => void;
  onApplyKeysPreset?: (presetId: string) => void;
  onOpenRightDockEditor?: () => void;
  onToggleBottomShortcutBar?: (visible: boolean) => void;
  // ── 悬浮按钮 / 方向 / 手柄布局 / 串流内文件传输 ──
  onToggleFloatingHandleAutoDim?: (enabled: boolean) => void;
  onToggleHideLeftFloatingBall?: (hidden: boolean) => void;
  onToggleHideRightQuickDock?: (hidden: boolean) => void;
  onChangeScreenOrientation?: (mode: 'auto' | 'landscape' | 'portrait') => void;
  onEditGamepadPosition?: () => void;
  onResetGamepadPosition?: () => void;
  onApplyGamepadPreset?: (presetId: string, mirrorX: boolean) => void;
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
const TAB_SESSION = 2;
const TAB_PERF = 3;

const TAB_LABELS: string[] = ['画面', '鼠键', '会话', '性能'];
const CODEC_OPTIONS: string[] = ['自动', 'AV1', 'HEVC', 'H.264'];
const BITRATE_PRESETS: string[] = ['自动', '15M', '35M', '80M'];

const BUILTIN_SHORTCUTS: BuiltinShortcutItem[] = [
  { label: 'Ctrl+Alt+Del', keys: [VirtualKey.VK_CONTROL, VirtualKey.VK_MENU, VirtualKey.VK_DELETE] },
  { label: 'Win+L', keys: [VirtualKey.VK_LWIN, 0x4C] },
  { label: '任务管理器', keys: [VirtualKey.VK_CONTROL, 0x10, VirtualKey.VK_ESCAPE] },
  { label: 'Esc', keys: [VirtualKey.VK_ESCAPE] },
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
  cursorScale: number = 100;
  networkWarningsEnabled: boolean = true;
  backgroundTaskEnabled: boolean = true;
  autoPipEnabled: boolean = false;
  hasAutoUnlockCredential: boolean = false;
  /** V6.6 悬浮控制中心：主机/应用标题与实时交互开关 */
  hostDisplayTitle: string = '';
  gameLookMode: boolean = false;
  showVirtualWasd: boolean = false;
  showCameraLookZone: boolean = false;
  cameraLookZoneMode: CameraLookMode = 'free';
  showBottomShortcutBar: boolean = false;
  floatingHandleAutoDim: boolean = true;
  hideLeftFloatingBall: boolean = false;
  hideRightQuickDock: boolean = false;
  screenOrientationMode: 'auto' | 'landscape' | 'portrait' = 'auto';

  // ── 抽屉布局 & 动画 & 内联帮助状态 ──
  @State private activeTab: number = TAB_SCREEN;
  @State private drawerOffsetX: number = 360;
  @State private isCompactLandscape: boolean = false;
  @State private drawerWidthVp: number = 348;
  @State private panelMarginVp: number = 12;
  @State private activeHelpKey: string = '';
  @State private activeHelpDoc: HelpDoc | null = null;
  private isClosing: boolean = false;
  private closeTimer: number = -1;

  // ── 屏幕 Tab 状态 ──
  @State private hostScreenOffLocal: boolean = false;
  @State private isTogglingHostScreenOff: boolean = false;
  @State private lockOnDisconnectLocal: boolean = false;
  @State private isTogglingLockOnDisconnect: boolean = false;
  @State private superScreenActiveLocal: boolean = false;
  @State private isTogglingSuperScreen: boolean = false;
  @State private hostDisplays: StreamDisplayItem[] = [];
  @State private monitorListExpanded: boolean = false;
  @State private isLoadingDisplays: boolean = false;
  private pendingDisplayRefresh: boolean = false;
  private displayRefreshSeq: number = 0;
  @State private isSwitchingDisplay: boolean = false;
  @State private videoCodecLocal: string = '自动';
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
  @State private cursorScaleLocal: number = 100;
  @State private gameLookModeLocal: boolean = false;
  @State private showVirtualWasdLocal: boolean = false;
  @State private showCameraLookZoneLocal: boolean = false;
  @State private cameraLookZoneModeLocal: CameraLookMode = 'free';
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
  @State private virtualControlMode: 'gamepad' | 'keys' = 'gamepad';
  @State private gamepadPresets: VirtualControlPresetRecord[] = [];
  @State private activeGamepadPresetId: string = 'builtin_gamepad_0';
  @State private keysPresets: VirtualControlPresetRecord[] = [];
  @State private activeKeysPresetId: string = 'builtin_keys_3d_general';
  @State private showControllerLocal: boolean = false;
  @State private controllerOpacityLocal: number = 0.75;
  @State private controllerScaleLocal: number = 1.0;
  @State private touchPassthroughLocal: boolean = false;
  @State private gyroEnabled: boolean = false;
  @State private gyroTargetMode: string = GYRO_TARGET_RIGHT_STICK;
  @State private gyroSensitivity: number = 1.0;
  @State private gyroInvertX: boolean = false;
  @State private gyroInvertY: boolean = false;
  @State private gyroActivationKey: number = GYRO_ACTIVATION_ALWAYS;
  private hasGyroscope: boolean = false;
  @State private keyInterceptorEnabledLocal: boolean = false;

  // ── 连接 Tab 状态 ──
  @State private hudModeLocal: string = 'off';
  @State private showOverlayLocal: boolean = false;
  @State private networkWarningsLocal: boolean = true;
  @State private holdQualityOnLossLocal: boolean = false;
  @State private currentBitrate: number = 0;
  @State private bitrateSliderValue: number = 0;
  @State private isAdjustingBitrate: boolean = false;
  @State private abrEnabled: boolean = false;
  private isTogglingAbr: boolean = false;
  private isSyncingAbrToggle: boolean = false;
  private bitrateDebounceTimer: number = -1;
  private pendingBitrateCommit: number | null = null;
  private bitrateOpSeq: number = 0;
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
  private touchGesturesGuideDialogController: CustomDialogController | undefined = undefined;

  @Styles cardStyle() {
    .backgroundColor(PG.CardBg)
    .borderRadius(OV_CARD_RADIUS)
    .border({ width: 1, color: PG.CardBorder })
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
    this.cursorScaleLocal = Math.max(1, Math.min(200, Math.round(this.cursorScale || 100)));
    this.gameLookModeLocal = this.gameLookMode;
    this.showVirtualWasdLocal = this.showVirtualWasd;
    this.showCameraLookZoneLocal = this.showCameraLookZone;
    this.cameraLookZoneModeLocal = this.cameraLookZoneMode;
    this.showBottomShortcutBarLocal = this.showBottomShortcutBar;
    this.showCustomKeysLocal = this.showCustomKeys;
    this.showControllerLocal = this.viewModel.showController;
    this.controllerOpacityLocal = this.controllerOpacity;
    this.controllerScaleLocal = this.controllerScale;
    this.touchPassthroughLocal = this.touchPassthrough;
    this.keyInterceptorEnabledLocal = this.keyInterceptorEnabled;

    const storedHud = AppStorage.get<string>('piulink_hud_mode');
    if (storedHud === 'off' || storedHud === 'simple' || storedHud === 'detailed') {
      this.hudModeLocal = this.viewModel.showOverlay ? (storedHud === 'off' ? 'simple' : storedHud) : 'off';
    } else {
      this.hudModeLocal = this.viewModel.showOverlay ? 'simple' : 'off';
    }
    this.showOverlayLocal = this.hudModeLocal !== 'off';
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
    this.loadAsyncPreferences().catch(() => {});
    this.loadGyroSettings();
    this.loadCustomKeyProfiles();
    this.loadGamepadPresets();
    this.loadKeysPresets();
    if (this.showCustomKeysLocal && !this.showControllerLocal) {
      this.virtualControlMode = 'keys';
    }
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
    if (this.closeTimer !== -1) {
      clearTimeout(this.closeTimer);
      this.closeTimer = -1;
    }
    this.isDpiMenuVisible = false;
    this.dpiMenuGeneration++;
    this.dpiPickerDialogController?.close();
    this.dpiPickerDialogController = undefined;
    this.touchModeDialogController?.close();
    this.touchModeDialogController = undefined;
    this.usbDriverDialogController?.close();
    this.usbDriverDialogController = undefined;
    this.touchGesturesGuideDialogController?.close();
    this.touchGesturesGuideDialogController = undefined;
    this.flushPendingBitrateChange();
  }

  private async loadAsyncPreferences(): Promise<void> {
    try {
      const savedCodec = await PreferencesUtil.get<string>(SettingsKeys.VIDEO_FORMAT, '自动');
      if (CODEC_OPTIONS.includes(savedCodec)) {
        this.videoCodecLocal = savedCodec;
      }
      const savedHoldQuality = await PreferencesUtil.get<boolean>(SettingsKeys.HOLD_QUALITY_ON_LOSS, false);
      this.holdQualityOnLossLocal = savedHoldQuality;
    } catch (_) {}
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
        this.drawerWidthVp = Math.max(304, Math.min(356, Math.round(vpWidth * (isWideScreen ? 0.44 : 0.56))));
      } else {
        this.drawerWidthVp = Math.max(296, Math.min(356, Math.round(vpWidth - this.panelMarginVp * 2)));
      }
    } catch (_) {
      this.isCompactLandscape = false;
      this.panelMarginVp = 12;
      this.drawerWidthVp = 348;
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
    this.flushPendingBitrateChange();
    const callbacks = this.callbacks;
    this.getUIContext().animateTo({
      duration: ANIMATION_DURATION_OUT,
      curve: Curve.FastOutLinearIn
    }, () => {
      this.drawerOffsetX = this.drawerWidthVp + 24;
    });
    if (this.closeTimer !== -1) {
      clearTimeout(this.closeTimer);
    }
    this.closeTimer = setTimeout(() => {
      this.closeTimer = -1;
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
    if (!this.callbacks.onRefreshDisplays) return;
    if (this.isLoadingDisplays) {
      this.pendingDisplayRefresh = true;
      return;
    }
    this.isLoadingDisplays = true;
    try {
      do {
        this.pendingDisplayRefresh = false;
        const seq = ++this.displayRefreshSeq;
        try {
          const items = await this.callbacks.onRefreshDisplays();
          if (seq === this.displayRefreshSeq && !this.pendingDisplayRefresh) {
            this.hostDisplays = items;
          }
        } catch (err) {
          Logger.warn('GameMenuDialog', `刷新主机屏幕失败: ${(err as Error).message}`);
        }
      } while (this.pendingDisplayRefresh);
    } finally {
      this.isLoadingDisplays = false;
    }
  }

  private getActiveDisplay(): StreamDisplayItem | null {
    if (this.hostDisplays.length === 0) return null;
    const cap = this.hostDisplays.find((item: StreamDisplayItem) => item.isCapturing);
    return cap ?? this.hostDisplays[0];
  }

  private getCurrentDisplayMode(): string {
    if (this.superScreenActiveLocal) return 'super';
    if (this.hostDisplays.some((d: StreamDisplayItem) => d.isVirtual)) return 'virtual';
    return 'physical';
  }

  private async selectDisplayMode(mode: string): Promise<void> {
    if (this.isTogglingSuperScreen) return;
    const current = this.getCurrentDisplayMode();
    if (mode === current) return;

    this.isTogglingSuperScreen = true;
    try {
      if (mode === 'super') {
        if (this.callbacks.onToggleSuperScreen) {
          const ok = await this.callbacks.onToggleSuperScreen(true);
          if (ok) {
            this.superScreenActiveLocal = true;
            this.refreshHostDisplays();
          }
        }
      } else if (mode === 'physical') {
        if (this.superScreenActiveLocal && this.callbacks.onToggleSuperScreen) {
          const ok = await this.callbacks.onToggleSuperScreen(false);
          if (ok) {
            this.superScreenActiveLocal = false;
            this.refreshHostDisplays();
          }
        } else if (this.callbacks.onCloseVirtualExtension) {
          const ok = await this.callbacks.onCloseVirtualExtension();
          if (ok) {
            this.refreshHostDisplays();
          }
        }
      } else if (mode === 'virtual') {
        if (this.superScreenActiveLocal && this.callbacks.onToggleSuperScreen) {
          const exited = await this.callbacks.onToggleSuperScreen(false);
          if (!exited) {
            ToastQueue.show({ message: '退出超级屏失败，已取消切换扩展屏', duration: 2000 });
            return;
          }
          this.superScreenActiveLocal = false;
        }
        if (this.callbacks.onExtendVirtualDisplay) {
          const ok = await this.callbacks.onExtendVirtualDisplay();
          if (ok) {
            this.refreshHostDisplays();
          }
        }
      }
    } finally {
      this.isTogglingSuperScreen = false;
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
    this.monitorListExpanded = true;
    this.refreshHostDisplays();
  }

  private async switchToDisplay(item: StreamDisplayItem): Promise<void> {
    if (!this.callbacks.onSwitchCaptureDisplay || this.isSwitchingDisplay) return;
    this.isSwitchingDisplay = true;
    try {
      const ok = await this.callbacks.onSwitchCaptureDisplay(item.id, item.label);
      if (ok) {
        this.displayRefreshSeq++;
        this.pendingDisplayRefresh = false;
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

  private selectVideoCodec(codec: string): void {
    if (this.videoCodecLocal === codec) return;
    this.videoCodecLocal = codec;
    PreferencesUtil.put(SettingsKeys.VIDEO_FORMAT, codec).catch(() => {});
    ToastQueue.show({ message: `解码方式已设为 ${codec}（下次协商生效）`, duration: 1800 });
  }

  // ── HUD 三态（关闭 / 简洁 / 详细·REC）联动 piulink_hud_mode ──
  private setHudMode(mode: string): void {
    this.hudModeLocal = mode;
    AppStorage.setOrCreate('piulink_hud_mode', mode);
    this.viewModel.showOverlay = mode !== 'off';
    this.showOverlayLocal = mode !== 'off';
    if (this.viewModel.overlayState?.config) {
      this.viewModel.overlayState.configVersion++;
    }
    this.callbacks.onHudModeChanged?.(mode);
    if (mode === 'detailed') {
      ToastQueue.show({ message: 'HUD · 详细（自动记录诊断日志）', duration: 1600 });
    } else if (mode === 'simple') {
      ToastQueue.show({ message: 'HUD · 简洁模式', duration: 1200 });
    } else {
      ToastQueue.show({ message: 'HUD · 已关闭', duration: 1200 });
    }
  }

  private cycleHudMode(): void {
    const next = this.hudModeLocal === 'off'
      ? 'simple'
      : (this.hudModeLocal === 'simple' ? 'detailed' : 'off');
    this.setHudMode(next);
  }

  private getHudQuickLabel(): string {
    if (this.hudModeLocal === 'detailed') return 'HUD·详';
    if (this.hudModeLocal === 'simple') return 'HUD·简';
    return 'HUD·关';
  }

  private getHudStatusLabel(): string {
    if (this.hudModeLocal === 'detailed') return '详细 · 自动日志';
    if (this.hudModeLocal === 'simple') return '简洁模式';
    return '已关闭';
  }

  private getHeaderMetaText(): string {
    const parts: string[] = [];
    const activeMon = this.getActiveDisplay();
    if (activeMon && activeMon.label.length > 0) {
      parts.push(activeMon.label);
    }
    if (this.viewModel.streamConfig) {
      parts.push(`${this.viewModel.streamConfig.fps} FPS`);
    }
    parts.push(this.videoCodecLocal);
    const rtt = this.viewModel.performanceStats?.networkLatency ?? 0;
    if (rtt > 0) {
      parts.push(`${Math.round(rtt)} ms`);
    } else if (this.currentBitrate > 0) {
      parts.push(this.formatBitrate(this.currentBitrate));
    }
    return parts.length > 0 ? parts.join(' · ') : '串流连接中';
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

  private getActiveBitratePreset(): string {
    if (this.abrEnabled) return '自动';
    if (this.currentBitrate === 15000) return '15M';
    if (this.currentBitrate === 35000) return '35M';
    if (this.currentBitrate === 80000) return '80M';
    return '';
  }

  private async selectBitratePreset(preset: string): Promise<void> {
    if (this.isSyncingAbrToggle || this.isTogglingAbr) {
      return;
    }
    if (this.bitrateDebounceTimer !== -1) {
      clearTimeout(this.bitrateDebounceTimer);
      this.bitrateDebounceTimer = -1;
    }
    this.pendingBitrateCommit = null;
    const opSeq = ++this.bitrateOpSeq;
    if (preset === '自动') {
      this.isAdjustingBitrate = false;
      const enabled = await this.handleToggleAbr(true, opSeq);
      if (!enabled && opSeq === this.bitrateOpSeq) {
        this.bitrateSliderValue = this.bitrateToSliderValue(this.currentBitrate);
      }
      return;
    }
    const targetKbps = preset === '15M' ? 15000 : (preset === '35M' ? 35000 : 80000);
    if (this.abrEnabled || this.viewModel.isAbrEnabled()) {
      const disabled = await this.handleToggleAbr(false, opSeq);
      if (opSeq !== this.bitrateOpSeq) return;
      if (!disabled || this.viewModel.isAbrEnabled()) {
        return;
      }
    }
    if (opSeq !== this.bitrateOpSeq) return;
    this.bitrateSliderValue = this.bitrateToSliderValue(targetKbps);
    this.isAdjustingBitrate = true;
    try {
      const success = await this.viewModel.setBitrate(targetKbps);
      if (opSeq !== this.bitrateOpSeq) return;
      if (success) {
        this.currentBitrate = targetKbps;
        PreferencesUtil.put(SettingsKeys.BITRATE, targetKbps).catch(() => {});
        PreferencesUtil.put(SettingsKeys.ADAPTIVE_BITRATE, false).catch(() => {});
        ToastQueue.show({ message: `码率已调整为 ${this.formatBitrate(targetKbps)}`, duration: 1600 });
      } else {
        this.bitrateSliderValue = this.bitrateToSliderValue(this.currentBitrate);
        ToastQueue.show({ message: '码率调整失败', duration: 1800 });
      }
    } catch (err) {
      if (opSeq !== this.bitrateOpSeq) return;
      this.bitrateSliderValue = this.bitrateToSliderValue(this.currentBitrate);
      ToastQueue.show({ message: `码率调整失败: ${(err as Error).message}`, duration: 1800 });
    } finally {
      if (opSeq === this.bitrateOpSeq) {
        this.isAdjustingBitrate = false;
      }
    }
  }

  private async toggleHoldQualityOnLoss(): Promise<void> {
    const next = !this.holdQualityOnLossLocal;
    this.holdQualityOnLossLocal = next;
    await PreferencesUtil.put(SettingsKeys.HOLD_QUALITY_ON_LOSS, next).catch(() => {});
    if (this.abrEnabled && this.viewModel.getSession()) {
      const effectiveMode = await this.resolveEffectiveAbrMode();
      await this.viewModel.startAbr(effectiveMode).catch(() => {});
    }
    ToastQueue.show({
      message: next ? '丢包优先保画质 · 已开启' : '丢包优先保画质 · 已关闭',
      duration: 1500
    });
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

  private async handleToggleAbr(isOn: boolean, callerOpSeq?: number): Promise<boolean> {
    if (this.isSyncingAbrToggle || this.isTogglingAbr) {
      return false;
    }
    if (callerOpSeq === undefined) {
      if (this.bitrateDebounceTimer !== -1) {
        clearTimeout(this.bitrateDebounceTimer);
        this.bitrateDebounceTimer = -1;
      }
      this.pendingBitrateCommit = null;
    }
    const opSeq = callerOpSeq !== undefined ? callerOpSeq : ++this.bitrateOpSeq;
    if (isOn === this.viewModel.isAbrEnabled()) {
      this.syncAbrToggleState(isOn);
      return true;
    }
    this.isTogglingAbr = true;
    try {
      if (isOn) {
        if (!this.viewModel.getSession()) {
          if (opSeq === this.bitrateOpSeq) {
            this.isAdjustingBitrate = false;
            this.bitrateSliderValue = this.bitrateToSliderValue(this.currentBitrate);
            this.syncAbrToggleState(this.viewModel.isAbrEnabled());
            ToastQueue.show({ message: '串流会话未就绪，无法启用智能码率', duration: 2000 });
          }
          return false;
        }
        const effectiveMode = await this.resolveEffectiveAbrMode();
        if (opSeq !== this.bitrateOpSeq) {
          return false;
        }
        await this.viewModel.startAbr(effectiveMode);
        const actualEnabled = this.viewModel.isAbrEnabled();
        if (opSeq !== this.bitrateOpSeq) {
          return false;
        }
        this.syncAbrToggleState(actualEnabled);
        if (actualEnabled) {
          PreferencesUtil.put(SettingsKeys.ADAPTIVE_BITRATE, true).catch(() => {});
          ToastQueue.show({ message: '智能码率已启用', duration: 2000 });
        } else {
          ToastQueue.show({ message: '智能码率启用失败，请检查串流状态', duration: 2000 });
        }
        return actualEnabled;
      } else {
        await this.viewModel.stopAbr();
        const actualEnabled = this.viewModel.isAbrEnabled();
        if (opSeq !== this.bitrateOpSeq) {
          return false;
        }
        this.syncAbrToggleState(actualEnabled);
        this.currentBitrate = this.viewModel.getCurrentBitrate();
        this.bitrateSliderValue = this.bitrateToSliderValue(this.currentBitrate);
        if (!actualEnabled) {
          ToastQueue.show({ message: '智能码率已关闭', duration: 2000 });
        } else {
          ToastQueue.show({ message: '智能码率关闭失败', duration: 2000 });
        }
        return !actualEnabled;
      }
    } catch (err) {
      if (opSeq === this.bitrateOpSeq) {
        this.syncAbrToggleState(this.viewModel.isAbrEnabled());
        Logger.warn('GameMenuDialog', `切换智能码率失败: ${(err as Error).message}`);
        ToastQueue.show({
          message: isOn ? '智能码率启用失败' : '智能码率关闭失败',
          duration: 2000
        });
      }
      return false;
    } finally {
      this.isTogglingAbr = false;
    }
  }

  private async commitBitrateChange(newBitrate: number, opSeq: number): Promise<void> {
    if (opSeq !== this.bitrateOpSeq) {
      return;
    }
    this.isAdjustingBitrate = true;
    try {
      const success = await this.viewModel.setBitrate(newBitrate);
      if (opSeq !== this.bitrateOpSeq) {
        return;
      }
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
      if (opSeq !== this.bitrateOpSeq) {
        return;
      }
      this.bitrateSliderValue = this.bitrateToSliderValue(this.currentBitrate);
      ToastQueue.show({ message: `码率调整失败: ${(err as Error).message}`, duration: 2000 });
    } finally {
      if (opSeq === this.bitrateOpSeq) {
        this.isAdjustingBitrate = false;
      }
    }
  }

  private flushPendingBitrateChange(): void {
    if (this.bitrateDebounceTimer !== -1) {
      clearTimeout(this.bitrateDebounceTimer);
      this.bitrateDebounceTimer = -1;
    }
    if (this.pendingBitrateCommit !== null && !this.abrEnabled) {
      const targetBitrate = this.pendingBitrateCommit;
      this.pendingBitrateCommit = null;
      const opSeq = ++this.bitrateOpSeq;
      this.commitBitrateChange(targetBitrate, opSeq).catch(() => {});
    } else {
      this.pendingBitrateCommit = null;
    }
  }

  private applyBitrateChange(): void {
    if (this.bitrateDebounceTimer !== -1) {
      clearTimeout(this.bitrateDebounceTimer);
    }
    const targetBitrate = this.sliderValueToBitrate(this.bitrateSliderValue);
    this.pendingBitrateCommit = targetBitrate;
    const opSeq = ++this.bitrateOpSeq;
    this.bitrateDebounceTimer = setTimeout(() => {
      this.bitrateDebounceTimer = -1;
      const pending = this.pendingBitrateCommit;
      this.pendingBitrateCommit = null;
      if (pending !== null && opSeq === this.bitrateOpSeq && !this.abrEnabled) {
        this.commitBitrateChange(pending, opSeq).catch(() => {});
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
    this.gyroTargetMode = gyroAssist.targetMode;
    this.gyroSensitivity = gyroAssist.sensitivityMultiplier;
    this.gyroInvertX = gyroAssist.invertX;
    this.gyroInvertY = gyroAssist.invertY;
    this.gyroActivationKey = gyroAssist.activationKey;
  }

  private async loadGamepadPresets(): Promise<void> {
    try {
      this.gamepadPresets = await VirtualControlPresetStore.list('gamepad');
      this.activeGamepadPresetId = await VirtualControlPresetStore.getActiveId('gamepad');
    } catch {
      // ignore
    }
  }

  private async loadKeysPresets(): Promise<void> {
    try {
      this.keysPresets = await VirtualControlPresetStore.list('keys');
      this.activeKeysPresetId = await VirtualControlPresetStore.getActiveId('keys');
    } catch {
      // ignore
    }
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

  private openHelp(helpKey: string): void {
    const doc = getHelpDoc(helpKey);
    if (doc !== null) {
      this.activeHelpKey = helpKey;
      this.activeHelpDoc = doc;
    }
  }

  private closeHelp(): void {
    this.activeHelpKey = '';
    this.activeHelpDoc = null;
  }

  private isTrackpadMode(): boolean {
    return this.currentTouchMode === TouchMode.TRACKPAD || this.currentTouchMode === TouchMode.DS5_TOUCHPAD_ZONE;
  }

  // ===========================================================================
  // 根布局：Pearl Mist Dark Glass 抽屉 + 内联「?」帮助弹层
  // ===========================================================================
  build() {
    Stack({ alignContent: Alignment.End }) {
      // 点击遮罩关闭菜单
      Column()
        .width('100%')
        .height('100%')
        .onClick(() => {
          this.animateOut();
        })

      // V2 Pearl Mist Dark Glass 悬浮控制抽屉
      Stack({ alignContent: Alignment.Center }) {
        Column() {
          this.DrawerHeader()
          this.QuickTilesBar()
          this.TabSegmentBar()

          Scroll() {
            Column({ space: this.isCompactLandscape ? 8 : 10 }) {
              if (this.activeTab === TAB_SCREEN) {
                this.ScreenTabContent()
              } else if (this.activeTab === TAB_INPUT) {
                this.InputTabContent()
              } else if (this.activeTab === TAB_SESSION) {
                this.SessionTabContent()
              } else {
                this.PerfTabContent()
              }
            }
            .width('100%')
            .padding({
              left: 14,
              right: 14,
              top: 2,
              bottom: 14
            })
          }
          .layoutWeight(1)
          .width('100%')
          .scrollBar(BarState.Off)
          .edgeEffect(EdgeEffect.Spring)

          this.DrawerFooter()
        }
        .width('100%')
        .height('100%')

        // 内联「?」玻璃帮助弹层
        if (this.activeHelpKey.length > 0) {
          this.HelpOverlay()
        }
      }
      .width(this.drawerWidthVp)
      .constraintSize({ maxWidth: 356 })
      .height('100%')
      .margin({
        top: this.panelMarginVp,
        bottom: this.panelMarginVp,
        right: this.panelMarginVp,
        left: this.panelMarginVp
      })
      .backgroundColor(PG.DrawerBg)
      .backdropBlur(OV_CARD_BLUR)
      .border({ width: 1, color: PG.DrawerBorder })
      .borderRadius(22)
      .clip(true)
      .shadow({ radius: 32, color: '#9902080B', offsetY: 8 })
      .translate({ x: this.drawerOffsetX })
    }
    .width('100%')
    .height('100%')
    .backgroundColor('#59040A0D')
  }

  // ===========================================================================
  // 通用组件：圆形「?」帮助按钮 & 抽屉内联玻璃帮助弹层
  // ===========================================================================
  @Builder
  HelpButton(helpKey: string) {
    Text('?')
      .fontSize(10)
      .fontWeight(FontWeight.Bold)
      .fontColor(PG.TextMedium)
      .width(18)
      .height(18)
      .textAlign(TextAlign.Center)
      .borderRadius(9)
      .backgroundColor(PG.HelpBg)
      .border({ width: 1, color: PG.HelpBorder })
      .onClick(() => {
        this.openHelp(helpKey);
      })
  }

  @Builder
  HelpOverlay() {
    Stack({ alignContent: Alignment.Center }) {
      Column()
        .width('100%')
        .height('100%')
        .backgroundColor(PG.OverlayBackdrop)
        .onClick(() => {
          this.closeHelp();
        })

      if (this.activeHelpDoc !== null) {
        Column({ space: 10 }) {
          Row({ space: 8 }) {
            Text('?')
              .fontSize(11)
              .fontWeight(FontWeight.Bold)
              .fontColor(PG.Mint)
              .width(20)
              .height(20)
              .textAlign(TextAlign.Center)
              .borderRadius(10)
              .backgroundColor(PG.GlacierSoftBg)

            Text(this.activeHelpDoc.title)
              .fontSize(OV_FONT_LG)
              .fontWeight(FontWeight.Bold)
              .fontColor(PG.TextBright)
              .layoutWeight(1)
              .maxLines(2)

            Text('关闭')
              .fontSize(OV_FONT_SM)
              .fontColor(PG.TextMedium)
              .padding({ left: 6, right: 2, top: 2, bottom: 2 })
              .onClick(() => {
                this.closeHelp();
              })
          }
          .width('100%')

          Text(this.activeHelpDoc.body)
            .fontSize(OV_FONT_MD)
            .fontColor('#C4D8DC')
            .lineHeight(18)
            .width('100%')

          Text(this.activeHelpDoc.tip)
            .fontSize(OV_FONT_SM)
            .fontColor(PG.Mint)
            .lineHeight(16)
            .width('100%')
            .padding({ left: 10, right: 10, top: 8, bottom: 8 })
            .borderRadius(11)
            .backgroundColor('#0FFFFFFF')

          Text('知道了')
            .fontSize(OV_FONT_MD)
            .fontWeight(FontWeight.Bold)
            .fontColor(PG.GlacierDark)
            .textAlign(TextAlign.Center)
            .width('100%')
            .padding({ top: 8, bottom: 8 })
            .borderRadius(11)
            .backgroundColor(PG.Glacier)
            .onClick(() => {
              this.closeHelp();
            })
        }
        .width('90%')
        .padding(14)
        .borderRadius(18)
        .backgroundColor(PG.HelpModalBg)
        .border({ width: 1, color: PG.GlacierSoftBorder })
        .shadow({ radius: 24, color: '#99000000', offsetY: 6 })
        .onClick(() => {})
      }
    }
    .width('100%')
    .height('100%')
  }

  // ===========================================================================
  // 1. 紧凑头部
  // ===========================================================================
  @Builder
  DrawerHeader() {
    Row({ space: 8 }) {
      Column({ space: 3 }) {
        Row({ space: 6 }) {
          Text(this.hostDisplayTitle.length > 0 ? this.hostDisplayTitle : '串流控制')
            .fontSize(this.isCompactLandscape ? OV_FONT_LG : OV_FONT_XL)
            .fontWeight(FontWeight.Bold)
            .fontColor(PG.TextBright)
            .maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis })
            .constraintSize({ maxWidth: 168 })

          Row({ space: 4 }) {
            Circle().width(5).height(5).fill(PG.Emerald)
            Text('热生效')
              .fontSize(10)
              .fontWeight(FontWeight.Medium)
              .fontColor(PG.Emerald)
          }
          .padding({ left: 7, right: 7, top: 2, bottom: 2 })
          .borderRadius(10)
          .backgroundColor(PG.EmeraldBg)
          .border({ width: 1, color: PG.EmeraldBorder })

          if (this.viewModel.actualHdr) {
            Text('HDR')
              .fontSize(10)
              .fontWeight(FontWeight.Bold)
              .fontColor(PG.GlacierDark)
              .padding({ left: 5, right: 5, top: 2, bottom: 2 })
              .borderRadius(8)
              .backgroundColor(PG.Gold)
          }
        }

        Text(this.getHeaderMetaText())
          .fontSize(OV_FONT_XS)
          .fontColor(PG.TextMedium)
          .maxLines(1)
          .textOverflow({ overflow: TextOverflow.Ellipsis })
      }
      .alignItems(HorizontalAlign.Start)
      .layoutWeight(1)

      Text('✕')
        .fontSize(13)
        .fontWeight(FontWeight.Bold)
        .fontColor('#C8DCE0')
        .width(30)
        .height(30)
        .textAlign(TextAlign.Center)
        .borderRadius(15)
        .backgroundColor('#14FFFFFF')
        .border({ width: 1, color: PG.CardBorder })
        .onClick(() => this.animateOut())
    }
    .width('100%')
    .padding({
      left: 14,
      right: 14,
      top: this.isCompactLandscape ? 10 : 14,
      bottom: this.isCompactLandscape ? 6 : 8
    })
  }

  // ===========================================================================
  // 2. 顶部「常用」4 快捷磁贴（隐私屏 / 切屏 / 键盘 / 触控）
  // ===========================================================================
  @Builder
  MenuSectionTitle(title: string, actionLabel?: string, onAction?: () => void) {
    Row({ space: 6 }) {
      Row()
        .width(3)
        .height(12)
        .borderRadius(2)
        .linearGradient({
          angle: 180,
          colors: [[PG.Glacier, 0.0], ['#3261E7', 1.0]]
        })
      Text(title)
        .fontSize(OV_FONT_SM)
        .fontWeight(FontWeight.Bold)
        .fontColor(PG.TextBright)
      Blank()
      if (actionLabel && actionLabel.length > 0 && onAction) {
        Text(actionLabel)
          .fontSize(OV_FONT_XS)
          .fontWeight(FontWeight.Medium)
          .fontColor(PG.GlacierText)
          .padding({ left: 8, right: 8, top: 3, bottom: 3 })
          .borderRadius(9)
          .backgroundColor(PG.GlacierSoftBg)
          .onClick(onAction)
      }
    }
    .width('100%')
    .alignItems(VerticalAlign.Center)
  }

  @Builder
  QuickTilesBar() {
    Column({ space: 6 }) {
      this.MenuSectionTitle('常用')
      Row({ space: 7 }) {
        this.QuickTile(
          $r('app.media.ic_shield'),
          '隐私屏',
          this.hostScreenOffLocal,
          () => {
            if (this.isTogglingHostScreenOff || !this.callbacks.onToggleHostScreenOff) return;
            const next = !this.hostScreenOffLocal;
            this.isTogglingHostScreenOff = true;
            this.callbacks.onToggleHostScreenOff(next).then((ok: boolean) => {
              if (ok) {
                this.hostScreenOffLocal = next;
              }
            }).catch(() => {}).finally(() => {
              this.isTogglingHostScreenOff = false;
            });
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
          $r('app.media.ic_keyboard'),
          '键盘',
          false,
          () => {
            this.callbacks.onToggleKeyboard?.();
            this.animateOut();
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
    }
    .width('100%')
    .padding({ left: 14, right: 14, bottom: this.isCompactLandscape ? 6 : 9 })
  }

  @Builder
  QuickTile(icon: Resource, label: string, active: boolean, onClick: () => void) {
    Column({ space: 4 }) {
      Image(icon)
        .width(this.isCompactLandscape ? 15 : 17)
        .height(this.isCompactLandscape ? 15 : 17)
        .fillColor(active ? PG.GlacierText : '#A7C4C9')
      Text(label)
        .fontSize(OV_FONT_SM)
        .fontWeight(active ? FontWeight.Bold : FontWeight.Medium)
        .fontColor(active ? PG.GlacierText : '#D6E6E8')
        .maxLines(1)
        .textOverflow({ overflow: TextOverflow.Ellipsis })
    }
    .layoutWeight(1)
    .height(this.isCompactLandscape ? 44 : 48)
    .justifyContent(FlexAlign.Center)
    .borderRadius(14)
    .backgroundColor(active ? PG.GlacierSoftBg : PG.CardBg)
    .border({ width: 1, color: active ? PG.GlacierSoftBorder : PG.CardBorder })
    .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.96 })
    .onClick(onClick)
  }

  // ===========================================================================
  // 3. 嵌入式 4 标签分段栏（Glacier 激活胶囊）
  // ===========================================================================
  @Builder
  TabSegmentBar() {
    Column() {
      Row({ space: 4 }) {
        ForEach(TAB_LABELS, (label: string, idx: number) => {
          Text(label)
            .fontSize(OV_FONT_MD)
            .fontWeight(this.activeTab === idx ? FontWeight.Bold : FontWeight.Medium)
            .fontColor(this.activeTab === idx ? PG.GlacierDark : PG.TextMedium)
            .textAlign(TextAlign.Center)
            .layoutWeight(1)
            .height(this.isCompactLandscape ? 28 : 32)
            .borderRadius(9)
            .backgroundColor(this.activeTab === idx ? PG.Glacier : Color.Transparent)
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
      .backgroundColor(PG.InsetBg)
      .border({ width: 1, color: PG.InsetBorder })
    }
    .width('100%')
    .padding({ left: 14, right: 14, bottom: this.isCompactLandscape ? 6 : 9 })
  }

  private async confirmDisconnect(): Promise<void> {
    try {
      const res = await this.getUIContext().getPromptAction().showDialog({
        title: '断开连接',
        message: '确定要断开当前串流连接吗？（远端电脑上的游戏或应用将继续运行）',
        buttons: [
          { text: '取消', color: '#8CA3AA' },
          { text: '断开连接', color: '#4DA6FF' }
        ]
      });
      if (res.index === 1) {
        this.callbacks.onDisconnect();
        this.callbacks.onClose?.();
      }
    } catch (_e) {
      // dialog dismissed
    }
  }

  private async confirmQuitGame(): Promise<void> {
    try {
      const res = await this.getUIContext().getPromptAction().showDialog({
        title: '退出串流并关闭远端应用',
        message: '此操作将强制关闭电脑上正在运行的串流应用/游戏，未保存的进度可能丢失。确定继续吗？',
        buttons: [
          { text: '取消', color: '#8CA3AA' },
          { text: '退出串流', color: '#FF5A5F' }
        ]
      });
      if (res.index === 1) {
        this.callbacks.onQuitGame();
        this.callbacks.onClose?.();
      }
    } catch (_e) {
      // dialog dismissed
    }
  }

  // ===========================================================================
  // 5. 底部操作栏（左侧：最小化 + 退出应用，右侧：红色带电源图标「断开串流」）
  // ===========================================================================
  @Builder
  DrawerFooter() {
    Row({ space: 8 }) {
      Text('最小化')
        .fontSize(OV_FONT_SM)
        .fontWeight(FontWeight.Medium)
        .fontColor(PG.TextBright)
        .padding({ left: 10, right: 10, top: 7, bottom: 7 })
        .borderRadius(14)
        .backgroundColor(PG.InsetBg)
        .border({ width: 1, color: PG.InsetBorder })
        .onClick(() => {
          this.animateOut();
        })

      Text('退出应用')
        .fontSize(OV_FONT_SM)
        .fontWeight(FontWeight.Medium)
        .fontColor('#A3BCC0')
        .padding({ left: 6, right: 6, top: 7, bottom: 7 })
        .onClick(() => {
          void this.confirmQuitGame();
        })

      Blank()

      Row({ space: 5 }) {
        Text('⏻')
          .fontSize(OV_FONT_MD)
          .fontColor(PG.CoralText)
        Text('断开串流')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Bold)
          .fontColor(PG.CoralText)
      }
      .padding({ left: 14, right: 14, top: 7, bottom: 7 })
      .borderRadius(18)
      .backgroundColor(PG.CoralBg)
      .border({ width: 1, color: PG.CoralBorder })
      .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.96 })
      .onClick(() => {
        void this.confirmDisconnect();
      })
    }
    .width('100%')
    .alignItems(VerticalAlign.Center)
    .padding({
      left: 14,
      right: 14,
      top: this.isCompactLandscape ? 8 : 10,
      bottom: this.isCompactLandscape ? 10 : 12
    })
    .backgroundColor('#40040A0D')
    .border({ width: { top: 1 }, color: PG.Divider })
  }

  // ===========================================================================
  // Tab 1 — 画面与画质 (SCREEN)
  // ===========================================================================
  @Builder
  ScreenTabContent() {
    this.MenuSectionTitle(
      '画面与画质',
      this.monitorListExpanded ? '收起切屏 ▴' : '更多画质与切屏 ›',
      () => {
        this.monitorListExpanded = !this.monitorListExpanded;
        if (this.monitorListExpanded && this.hostDisplays.length === 0) {
          this.refreshHostDisplays();
        }
      }
    )

    // 1. 显示模式（互斥三态：物理屏 / 超级屏 / 附加屏）
    Column({ space: 8 }) {
      Row() {
        Row({ space: 6 }) {
          Text('显示模式')
            .fontSize(OV_FONT_MD)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.TextMedium)
          this.HelpButton('displayMode')
        }
        Blank()
        Text(this.isLoadingDisplays ? '刷新中...' : '刷新')
          .fontSize(OV_FONT_SM)
          .fontColor(PG.Glacier)
          .onClick(() => this.refreshHostDisplays())
      }
      .width('100%')

      Row({ space: 4 }) {
        this.DisplayModeSegment('物理屏', 'physical')
        this.DisplayModeSegment(this.isTogglingSuperScreen ? '切换中' : '超级屏', 'super')
        this.DisplayModeSegment('附加屏', 'virtual')
      }
      .width('100%')
      .padding(3)
      .borderRadius(11)
      .backgroundColor(PG.InsetBg)
      .border({ width: 1, color: PG.InsetBorder })
    }
    .width('100%')
    .padding(11)
    .cardStyle()

    // 2. 折叠式当前屏幕选择器（默认单行胶囊，点击展开多屏列表）
    Column() {
      Row({ space: 8 }) {
        Row({ space: 6 }) {
          Circle()
            .width(7)
            .height(7)
            .fill(this.hostDisplays.length > 0 ? PG.Emerald : PG.TextMuted)
          Text(this.getActiveDisplay()?.label ?? (this.isLoadingDisplays ? '正在读取屏幕...' : '当前屏幕'))
            .fontSize(OV_FONT_MD)
            .fontWeight(FontWeight.Bold)
            .fontColor(PG.TextBright)
            .maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis })
            .constraintSize({ maxWidth: 120 })
          if ((this.getActiveDisplay()?.detail ?? '').length > 0) {
            Text(this.getActiveDisplay()?.detail ?? '')
              .fontSize(OV_FONT_XS)
              .fontColor(PG.TextMedium)
              .maxLines(1)
              .textOverflow({ overflow: TextOverflow.Ellipsis })
              .layoutWeight(1)
          }
        }
        .layoutWeight(1)

        Row({ space: 4 }) {
          Text(this.hostDisplays.length > 0 ? `${this.hostDisplays.length} 台屏幕` : '选择屏幕')
            .fontSize(OV_FONT_XS)
            .fontColor(PG.Mint)
          Text(this.monitorListExpanded ? '▴' : '▾')
            .fontSize(11)
            .fontColor(PG.Mint)
        }
        .padding({ left: 8, right: 8, top: 4, bottom: 4 })
        .borderRadius(12)
        .backgroundColor('#12FFFFFF')
      }
      .width('100%')
      .padding({ left: 11, right: 11, top: 10, bottom: 10 })
      .onClick(() => {
        this.monitorListExpanded = !this.monitorListExpanded;
        if (this.monitorListExpanded && this.hostDisplays.length === 0) {
          this.refreshHostDisplays();
        }
      })

      if (this.monitorListExpanded) {
        Column({ space: 6 }) {
          Row().width('100%').height(1).backgroundColor(PG.Divider)

          if (this.hostDisplays.length === 0) {
            Text(this.isLoadingDisplays ? '正在获取主机屏幕...' : '暂无可用显示器信息，点击上方刷新重试')
              .fontSize(OV_FONT_SM)
              .fontColor(PG.TextMuted)
              .width('100%')
              .padding({ left: 11, right: 11, top: 6, bottom: 6 })
          } else {
            Column({ space: 5 }) {
              ForEach(this.hostDisplays, (item: StreamDisplayItem) => {
                Row({ space: 8 }) {
                  Column({ space: 2 }) {
                    Row({ space: 5 }) {
                      Text(item.label)
                        .fontSize(OV_FONT_MD)
                        .fontWeight(item.isCapturing ? FontWeight.Bold : FontWeight.Medium)
                        .fontColor(PG.TextBright)
                        .maxLines(1)
                        .textOverflow({ overflow: TextOverflow.Ellipsis })
                      if (item.isCapturing) {
                        Text('● 当前')
                          .fontSize(10)
                          .fontColor(PG.Emerald)
                      }
                      if (item.isPrimary) {
                        Text('主屏')
                          .fontSize(10)
                          .fontColor(PG.GlacierText)
                          .padding({ left: 5, right: 5, top: 1, bottom: 1 })
                          .borderRadius(6)
                          .backgroundColor(PG.GlacierSoftBg)
                      }
                      if (item.isVirtual) {
                        Text('虚拟')
                          .fontSize(10)
                          .fontColor(PG.Mint)
                          .padding({ left: 5, right: 5, top: 1, bottom: 1 })
                          .borderRadius(6)
                          .backgroundColor(PG.EmeraldBg)
                      }
                    }
                    if (item.detail.length > 0) {
                      Text(item.detail)
                        .fontSize(OV_FONT_XS)
                        .fontColor(PG.TextMuted)
                    }
                  }
                  .alignItems(HorizontalAlign.Start)
                  .layoutWeight(1)

                  Text(item.isCapturing ? '已选' : '切换')
                    .fontSize(OV_FONT_SM)
                    .fontWeight(FontWeight.Medium)
                    .fontColor(item.isCapturing ? PG.Glacier : PG.TextMedium)
                }
                .width('100%')
                .padding({ left: 10, right: 10, top: 7, bottom: 7 })
                .borderRadius(10)
                .backgroundColor(item.isCapturing ? PG.GlacierSoftBg : PG.InsetBg)
                .border({ width: 1, color: item.isCapturing ? PG.GlacierSoftBorder : PG.InsetBorder })
                .onClick(() => this.switchToDisplay(item))
              }, (item: StreamDisplayItem) => `${item.id}_${item.isCapturing ? '1' : '0'}`)
            }
            .width('100%')
            .padding({ left: 10, right: 10 })
          }

          Row({ space: 8 }) {
            Text('扩展虚拟屏')
              .fontSize(OV_FONT_SM)
              .fontWeight(FontWeight.Medium)
              .fontColor(PG.GlacierText)
              .textAlign(TextAlign.Center)
              .layoutWeight(1)
              .padding({ top: 7, bottom: 7 })
              .borderRadius(9)
              .backgroundColor(PG.GlacierSoftBg)
              .border({ width: 1, color: PG.GlacierSoftBorder })
              .onClick(async () => {
                if (!this.callbacks.onExtendVirtualDisplay) return;
                const ok = await this.callbacks.onExtendVirtualDisplay();
                if (ok) this.refreshHostDisplays();
              })

            Text('关闭扩展屏')
              .fontSize(OV_FONT_SM)
              .fontWeight(FontWeight.Medium)
              .fontColor(PG.CoralText)
              .textAlign(TextAlign.Center)
              .layoutWeight(1)
              .padding({ top: 7, bottom: 7 })
              .borderRadius(9)
              .backgroundColor(PG.CoralBg)
              .border({ width: 1, color: PG.CoralBorder })
              .onClick(async () => {
                if (!this.callbacks.onCloseVirtualExtension) return;
                const ok = await this.callbacks.onCloseVirtualExtension();
                if (ok) this.refreshHostDisplays();
              })
          }
          .width('100%')
          .padding({ left: 10, right: 10, bottom: 10 })
        }
        .width('100%')
        .backgroundColor('#33040A0D')
      }
    }
    .width('100%')
    .clip(true)
    .cardStyle()

    // 3. 动态码率（预设胶囊 + 精细滑块）
    this.BitrateCard()

    // 4. 内联解码器/编码格式选择 + 主机 DPI / 本地放大重置 / 窗口模式
    Column({ space: 8 }) {
      Row() {
        Row({ space: 6 }) {
          Text('编码与解码')
            .fontSize(OV_FONT_MD)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.TextMedium)
          this.HelpButton('codec')
        }
        Blank()
        Text(this.videoCodecLocal === '自动' ? '自动 · 硬解' : `${this.videoCodecLocal} · 硬解`)
          .fontSize(OV_FONT_XS)
          .fontColor(PG.Emerald)
      }
      .width('100%')

      Row({ space: 4 }) {
        ForEach(CODEC_OPTIONS, (codec: string) => {
          Text(codec)
            .fontSize(OV_FONT_SM)
            .fontWeight(this.videoCodecLocal === codec ? FontWeight.Bold : FontWeight.Medium)
            .fontColor(this.videoCodecLocal === codec ? PG.GlacierDark : PG.TextMedium)
            .textAlign(TextAlign.Center)
            .layoutWeight(1)
            .padding({ top: 6, bottom: 6 })
            .borderRadius(8)
            .backgroundColor(this.videoCodecLocal === codec ? PG.Glacier : Color.Transparent)
            .onClick(() => this.selectVideoCodec(codec))
        }, (codec: string) => codec)
      }
      .width('100%')
      .padding(3)
      .borderRadius(11)
      .backgroundColor(PG.InsetBg)
      .border({ width: 1, color: PG.InsetBorder })

      Row().width('100%').height(1).backgroundColor(PG.Divider)

      Row({ space: 8 }) {
        Row({ space: 6 }) {
          Image($r('app.media.ic_dial'))
            .width(14)
            .height(14)
            .fillColor(PG.Glacier)
          Text('主机 DPI')
            .fontSize(OV_FONT_SM)
            .fontColor(PG.TextBright)
          Blank()
          Text(this.isLoadingDpi ? '读取中' : (this.dpiScaleOptions?.currentScalePercent ? `${this.dpiScaleOptions.currentScalePercent}%` : '档位 ›'))
            .fontSize(OV_FONT_SM)
            .fontColor(PG.Glacier)
        }
        .layoutWeight(1)
        .padding({ left: 10, right: 10, top: 8, bottom: 8 })
        .borderRadius(10)
        .backgroundColor(PG.InsetBg)
        .border({ width: 1, color: PG.InsetBorder })
        .onClick(() => {
          this.openDisplayScalePicker().catch(() => {});
        })

        Row({ space: 4 }) {
          Text('重置缩放')
            .fontSize(OV_FONT_SM)
            .fontColor(PG.GlacierText)
        }
        .padding({ left: 10, right: 10, top: 8, bottom: 8 })
        .borderRadius(10)
        .backgroundColor(PG.InsetBg)
        .border({ width: 1, color: PG.InsetBorder })
        .onClick(() => {
          this.callbacks.onResetPanZoom?.();
        })
      }
      .width('100%')

      if (deviceInfo.deviceType === '2in1') {
        Row() {
          Text(this.isFullscreen ? '切换窗口模式' : '切换全屏模式')
            .fontSize(OV_FONT_SM)
            .fontColor(PG.TextMedium)
          Blank()
          Text('切换 ›')
            .fontSize(OV_FONT_SM)
            .fontColor(PG.Glacier)
        }
        .width('100%')
        .padding({ top: 4 })
        .onClick(() => {
          this.callbacks.onToggleWindowMode?.();
          this.animateOut();
        })
      }
    }
    .width('100%')
    .padding(11)
    .cardStyle()

    // 4. 2 列 Bento 功能磁贴（隐私屏 + 画面缩放）
    Row({ space: 8 }) {
      this.BentoFeatureTile(
        '隐私屏',
        '熄灭主机屏幕',
        this.hostScreenOffLocal,
        'privacy',
        () => {
          if (this.isTogglingHostScreenOff || !this.callbacks.onToggleHostScreenOff) return;
          const next = !this.hostScreenOffLocal;
          this.isTogglingHostScreenOff = true;
          this.callbacks.onToggleHostScreenOff(next).then((ok: boolean) => {
            if (ok) {
              this.hostScreenOffLocal = next;
            }
          }).catch(() => {}).finally(() => {
            this.isTogglingHostScreenOff = false;
          });
        }
      )
      this.BentoFeatureTile(
        '画面缩放',
        '双指缩放平移',
        this.isPanZoomActiveLocal,
        'panZoom',
        () => {
          this.isPanZoomActiveLocal = !this.isPanZoomActiveLocal;
          this.callbacks.onTogglePanZoom?.();
        }
      )
    }
    .width('100%')

    // 5. 画面方向（3 段胶囊）+ 界面浮层（1 行 3 枚正向芯片开关）
    Column({ space: 9 }) {
      Row({ space: 8 }) {
        Text('画面方向')
          .fontSize(OV_FONT_MD)
          .fontColor(PG.TextMedium)
        Blank()
        Row({ space: 3 }) {
          this.OrientationModePill('自动', 'auto')
          this.OrientationModePill('横屏', 'landscape')
          this.OrientationModePill('竖屏', 'portrait')
        }
        .width(166)
        .padding(3)
        .borderRadius(9)
        .backgroundColor(PG.InsetBg)
        .border({ width: 1, color: PG.InsetBorder })
      }
      .width('100%')

      Row().width('100%').height(1).backgroundColor(PG.Divider)

      Row() {
        Row({ space: 6 }) {
          Text('界面浮层')
            .fontSize(OV_FONT_MD)
            .fontColor(PG.TextMedium)
          this.HelpButton('overlayUi')
        }
        Blank()
        Text('亮起 = 开启')
          .fontSize(10)
          .fontColor(PG.TextMuted)
      }
      .width('100%')

      Row({ space: 6 }) {
        this.PositiveChip('◐ 自动变暗', this.floatingHandleAutoDimLocal, () => {
          const next = !this.floatingHandleAutoDimLocal;
          this.floatingHandleAutoDimLocal = next;
          this.callbacks.onToggleFloatingHandleAutoDim?.(next);
        })
        this.PositiveChip('◉ 左悬浮球', !this.hideLeftFloatingBallLocal, () => {
          const nextHidden = !this.hideLeftFloatingBallLocal;
          this.hideLeftFloatingBallLocal = nextHidden;
          this.callbacks.onToggleHideLeftFloatingBall?.(nextHidden);
        })
        this.PositiveChip('▤ 右快捷栏', !this.hideRightQuickDockLocal, () => {
          const nextHidden = !this.hideRightQuickDockLocal;
          this.hideRightQuickDockLocal = nextHidden;
          this.callbacks.onToggleHideRightQuickDock?.(nextHidden);
        })
      }
      .width('100%')
    }
    .width('100%')
    .padding(11)
    .cardStyle()
    // 6. HDR 显示切换
    Row({ space: 8 }) {
      Image($r('app.media.ic_sun')).width(15).height(15).fillColor(PG.Gold)
      Column({ space: 2 }) {
        Text('HDR 显示切换')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Medium)
          .fontColor(PG.TextBright)
        Text(this.viewModel.actualHdr ? '当前状态：HDR 已开启 (Win+Alt+B)' : '当前状态：SDR (发送 Win+Alt+B)')
          .fontSize(OV_FONT_XS)
          .fontColor(PG.TextMuted)
      }
      .alignItems(HorizontalAlign.Start)
      .layoutWeight(1)

      Text('切换 ›')
        .fontSize(OV_FONT_SM)
        .fontWeight(FontWeight.Medium)
        .fontColor(PG.GlacierText)
        .padding({ left: 10, right: 10, top: 5, bottom: 5 })
        .borderRadius(9)
        .backgroundColor(PG.GlacierSoftBg)
        .border({ width: 1, color: PG.GlacierSoftBorder })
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
    .padding(11)
    .cardStyle()
  }

  @Builder
  DisplayModeSegment(label: string, mode: string) {
    Text(label)
      .fontSize(OV_FONT_SM)
      .fontWeight(this.getCurrentDisplayMode() === mode ? FontWeight.Bold : FontWeight.Medium)
      .fontColor(this.getCurrentDisplayMode() === mode ? PG.GlacierDark : PG.TextMedium)
      .textAlign(TextAlign.Center)
      .layoutWeight(1)
      .padding({ top: 6, bottom: 6 })
      .borderRadius(8)
      .backgroundColor(this.getCurrentDisplayMode() === mode ? PG.Glacier : Color.Transparent)
      .opacity(this.isTogglingSuperScreen ? 0.7 : 1.0)
      .onClick(() => {
        this.selectDisplayMode(mode).catch(() => {});
      })
  }

  @Builder
  OrientationModePill(label: string, mode: 'auto' | 'landscape' | 'portrait') {
    Text(label)
      .fontSize(OV_FONT_XS)
      .fontWeight(this.screenOrientationLocal === mode ? FontWeight.Bold : FontWeight.Medium)
      .fontColor(this.screenOrientationLocal === mode ? PG.GlacierDark : PG.TextMedium)
      .textAlign(TextAlign.Center)
      .layoutWeight(1)
      .padding({ top: 5, bottom: 5 })
      .borderRadius(7)
      .backgroundColor(this.screenOrientationLocal === mode ? PG.Glacier : Color.Transparent)
      .onClick(() => {
        if (this.screenOrientationLocal !== mode) {
          this.screenOrientationLocal = mode;
          this.callbacks.onChangeScreenOrientation?.(mode);
        }
      })
  }

  @Builder
  BentoFeatureTile(
    title: string,
    subtitle: string,
    active: boolean,
    helpKey: string,
    onToggle: () => void
  ) {
    Column({ space: 7 }) {
      Row() {
        Circle()
          .width(8)
          .height(8)
          .fill(active ? PG.Glacier : '#40FFFFFF')
        Blank()
        this.HelpButton(helpKey)
      }
      .width('100%')

      Column({ space: 2 }) {
        Text(title)
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Bold)
          .fontColor(PG.TextBright)
          .maxLines(1)
        Text(subtitle)
          .fontSize(OV_FONT_XS)
          .fontColor(active ? PG.GlacierText : PG.TextMuted)
          .maxLines(1)
          .textOverflow({ overflow: TextOverflow.Ellipsis })
      }
      .alignItems(HorizontalAlign.Start)
      .width('100%')
    }
    .layoutWeight(1)
    .padding(10)
    .borderRadius(OV_CARD_RADIUS)
    .backgroundColor(active ? PG.GlacierSoftBg : PG.CardBg)
    .border({ width: 1, color: active ? PG.GlacierSoftBorder : PG.CardBorder })
    .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.97 })
    .onClick(onToggle)
  }

  @Builder
  PositiveChip(label: string, active: boolean, onClick: () => void) {
    Text(label)
      .fontSize(OV_FONT_XS)
      .fontWeight(active ? FontWeight.Bold : FontWeight.Medium)
      .fontColor(active ? PG.GlacierText : PG.TextMuted)
      .textAlign(TextAlign.Center)
      .maxLines(1)
      .textOverflow({ overflow: TextOverflow.Ellipsis })
      .layoutWeight(1)
      .padding({ left: 4, right: 4, top: 7, bottom: 7 })
      .borderRadius(9)
      .backgroundColor(active ? PG.GlacierSoftBg : '#0BFFFFFF')
      .border({ width: 1, color: active ? PG.GlacierSoftBorder : PG.InsetBorder })
      .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.96 })
      .onClick(onClick)
  }

  // ===========================================================================
  // Tab 2 — 鼠标与键盘 (INPUT)
  // ===========================================================================
  @Builder
  InputTabContent() {
    this.MenuSectionTitle('鼠标与键盘')

    // 1. 鼠标模式（桌面模式 / 游戏模式（锁鼠））+ 触控设置
    Column({ space: 9 }) {
      Row() {
        Row({ space: 6 }) {
          Text('鼠标模式')
            .fontSize(OV_FONT_MD)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.TextMedium)
          this.HelpButton('gameLook')
        }
        Blank()
        Text(this.gameLookModeLocal ? '游戏模式（锁鼠）' : '桌面模式')
          .fontSize(OV_FONT_XS)
          .fontColor(PG.Glacier)
      }
      .width('100%')

      Row({ space: 4 }) {
        Text('桌面模式')
          .fontSize(OV_FONT_SM)
          .fontWeight(!this.gameLookModeLocal ? FontWeight.Bold : FontWeight.Medium)
          .fontColor(!this.gameLookModeLocal ? PG.GlacierDark : PG.TextMedium)
          .textAlign(TextAlign.Center)
          .layoutWeight(1)
          .height(28)
          .borderRadius(8)
          .backgroundColor(!this.gameLookModeLocal ? PG.Glacier : Color.Transparent)
          .onClick(() => {
            if (this.gameLookModeLocal) {
              this.gameLookModeLocal = false;
              this.callbacks.onToggleGameLook?.(false);
            }
          })

        Text('游戏模式（锁鼠）')
          .fontSize(OV_FONT_SM)
          .fontWeight(this.gameLookModeLocal ? FontWeight.Bold : FontWeight.Medium)
          .fontColor(this.gameLookModeLocal ? PG.GlacierDark : PG.TextMedium)
          .textAlign(TextAlign.Center)
          .layoutWeight(1)
          .height(28)
          .borderRadius(8)
          .backgroundColor(this.gameLookModeLocal ? PG.Glacier : Color.Transparent)
          .onClick(() => {
            if (!this.gameLookModeLocal) {
              this.gameLookModeLocal = true;
              this.callbacks.onToggleGameLook?.(true);
            }
          })
      }
      .width('100%')
      .padding(3)
      .borderRadius(11)
      .backgroundColor(PG.InsetBg)
      .border({ width: 1, color: PG.InsetBorder })

      Text('桌面模式：正常移动光标办公；游戏模式（锁鼠）：相对位移，适合 3D 视角。')
        .fontSize(OV_FONT_XS)
        .fontColor(PG.TextMuted)
        .width('100%')

      Row().width('100%').height(1).backgroundColor(PG.Divider)

      Row() {
        Row({ space: 6 }) {
          Text('触屏交互方式')
            .fontSize(OV_FONT_MD)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.TextMedium)
          this.HelpButton('touchMode')
        }
        Blank()
        Text('手势说明')
          .fontSize(OV_FONT_XS)
          .fontColor(PG.Glacier)
          .padding({ left: 7, right: 7, top: 3, bottom: 3 })
          .borderRadius(8)
          .backgroundColor(PG.GlacierSoftBg)
          .margin({ right: 6 })
          .onClick(() => {
            this.touchGesturesGuideDialogController?.close();
            this.touchGesturesGuideDialogController = new CustomDialogController({
              builder: TouchGesturesGuideDialog({}),
              autoCancel: true,
              customStyle: true,
              alignment: DialogAlignment.Center
            });
            this.touchGesturesGuideDialogController.open();
          })
        Text('更多 ›')
          .fontSize(OV_FONT_XS)
          .fontColor(PG.Glacier)
          .onClick(() => this.showTouchModeDialog())
      }
      .width('100%')

      Row({ space: 4 }) {
        this.TouchModePill('触控板模式', TouchMode.TRACKPAD)
        this.TouchModePill('直接点击', TouchMode.DIRECT)
      }
      .width('100%')
      .padding(3)
      .borderRadius(11)
      .backgroundColor(PG.InsetBg)
      .border({ width: 1, color: PG.InsetBorder })

      // 触控板灵敏度
      Column({ space: 2 }) {
        Row() {
          Text('触控板灵敏度')
            .fontSize(OV_FONT_SM)
            .fontColor(PG.TextMedium)
          Blank()
          Text(`${this.touchpadSensitivityLocal.toFixed(1)}x`)
            .fontSize(OV_FONT_SM)
            .fontWeight(FontWeight.Bold)
            .fontColor(PG.Glacier)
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
          .blockColor(PG.Glacier)
          .trackColor(PG.Track)
          .selectedColor(PG.Glacier)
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

      // 2 列内嵌 Bento 开关磁贴（本地光标 + 3D 视角）
      Row({ space: 8 }) {
        this.BentoFeatureTile(
          '本地光标',
          '低延迟跟手指针',
          this.showLocalCursorLocal,
          'localCursor',
          () => {
            const next = !this.showLocalCursorLocal;
            this.showLocalCursorLocal = next;
            this.callbacks.onToggleLocalCursor?.(next);
          }
        )
        this.BentoFeatureTile(
          '3D 视角',
          '相对锁鼠转视角',
          this.gameLookModeLocal,
          'gameLook',
          () => {
            const next = !this.gameLookModeLocal;
            this.gameLookModeLocal = next;
            this.callbacks.onToggleGameLook?.(next);
          }
        )
      }
      .width('100%')

      // 鼠标指针大小 (1%–200%)
      Column({ space: 2 }) {
        Row() {
          Text('鼠标指针大小')
            .fontSize(OV_FONT_SM)
            .fontColor(PG.TextMedium)
          Blank()
          Text(`${this.cursorScaleLocal}%`)
            .fontSize(OV_FONT_SM)
            .fontWeight(FontWeight.Bold)
            .fontColor(PG.Glacier)
        }
        .width('100%')

        Slider({
          value: this.cursorScaleLocal,
          min: 1,
          max: 200,
          step: 1,
          style: SliderStyle.OutSet
        })
          .width('100%')
          .blockColor(PG.Glacier)
          .trackColor(PG.Track)
          .selectedColor(PG.Glacier)
          .sliderInteractionMode(SliderInteraction.SLIDE_ONLY)
          .onChange((value: number, mode: SliderChangeMode) => {
            const clamped = Math.max(1, Math.min(200, Math.round(value)));
            this.cursorScaleLocal = clamped;
            if (mode === SliderChangeMode.End || mode === SliderChangeMode.Click || mode === SliderChangeMode.Moving) {
              this.callbacks.onCursorScaleChange?.(clamped);
            }
          })
      }
      .width('100%')
    }
    .width('100%')
    .padding(11)
    .cardStyle()

    // 2. 常用快捷组合键 + 自定义快捷键（紧跟鼠标模式下方）
    this.ShortcutCard()

    // 3. 键盘与快捷开关（1 行 3 枚正向芯片 + 2x2 工具矩阵）
    Column({ space: 9 }) {
      Row() {
        Row({ space: 6 }) {
          Text('键盘与快捷开关')
            .fontSize(OV_FONT_MD)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.TextMedium)
          this.HelpButton('quickInput')
        }
        Blank()
        Text('亮起 = 开启')
          .fontSize(10)
          .fontColor(PG.TextMuted)
      }
      .width('100%')

      Row({ space: 6 }) {
        this.PositiveChip('▤ 底部栏', this.showBottomShortcutBarLocal, () => {
          const next = !this.showBottomShortcutBarLocal;
          this.showBottomShortcutBarLocal = next;
          this.callbacks.onToggleBottomShortcutBar?.(next);
        })
        this.PositiveChip('🎮 WASD', this.showVirtualWasdLocal, () => {
          const next = !this.showVirtualWasdLocal;
          this.showVirtualWasdLocal = next;
          this.callbacks.onToggleVirtualWasd?.(next);
        })
        this.PositiveChip(this.micActive ? '🎤 麦·开' : '🎤 麦克风', this.micActive, () => {
          this.handleToggleMicrophone();
        })
      }
      .width('100%')

      if (this.micDetail.length > 0 && this.micActive) {
        Text(this.micDetail)
          .fontSize(OV_FONT_XS)
          .fontColor(PG.Emerald)
          .maxLines(1)
          .textOverflow({ overflow: TextOverflow.Ellipsis })
          .width('100%')
      }

      Row().width('100%').height(1).backgroundColor(PG.Divider)

      // 2x2 快捷工具按钮
      Row({ space: 6 }) {
        Row({ space: 6 }) {
          Image($r('app.media.ic_keyboard'))
            .width(14)
            .height(14)
            .fillColor(PG.TextBright)
          Text('屏幕键盘')
            .fontSize(OV_FONT_SM)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.TextBright)
        }
        .layoutWeight(1)
        .height(36)
        .justifyContent(FlexAlign.Center)
        .borderRadius(10)
        .backgroundColor(PG.InsetBg)
        .border({ width: 1, color: PG.InsetBorder })
        .onClick(() => {
          this.callbacks.onToggleKeyboard?.();
          this.animateOut();
        })

        Row({ space: 6 }) {
          Image($r('app.media.ic_copy'))
            .width(14)
            .height(14)
            .fillColor(PG.Glacier)
          Text(this.isSyncingClipboard ? '发送中...' : '发送剪贴板')
            .fontSize(OV_FONT_SM)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.GlacierText)
        }
        .layoutWeight(1)
        .height(36)
        .justifyContent(FlexAlign.Center)
        .borderRadius(10)
        .backgroundColor(PG.InsetBg)
        .border({ width: 1, color: PG.InsetBorder })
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

      Row({ space: 6 }) {
        Row({ space: 6 }) {
          Text('⚙')
            .fontSize(13)
            .fontColor(PG.TextBright)
          Text('右侧按钮')
            .fontSize(OV_FONT_SM)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.TextBright)
        }
        .layoutWeight(1)
        .height(36)
        .justifyContent(FlexAlign.Center)
        .borderRadius(10)
        .backgroundColor(PG.InsetBg)
        .border({ width: 1, color: PG.InsetBorder })
        .onClick(() => {
          this.callbacks.onOpenRightDockEditor?.();
          this.animateOut();
        })

        Row({ space: 6 }) {
          Text('⊕')
            .fontSize(13)
            .fontColor(PG.Glacier)
          Text('WASD 布局')
            .fontSize(OV_FONT_SM)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.GlacierText)
        }
        .layoutWeight(1)
        .height(36)
        .justifyContent(FlexAlign.Center)
        .borderRadius(10)
        .backgroundColor(PG.InsetBg)
        .border({ width: 1, color: PG.InsetBorder })
        .onClick(() => {
          this.callbacks.onEditWasdLayout?.();
          this.animateOut();
        })
      }
      .width('100%')

      // 右半屏 3D 视角滑动区开关 + 编辑
      Row({ space: 6 }) {
        this.PositiveChip(
          this.showCameraLookZoneLocal
            ? `🎯 视角区·${cameraLookModeLabel(this.cameraLookZoneModeLocal)}`
            : '🎯 3D 视角区',
          this.showCameraLookZoneLocal,
          () => {
            const next = !this.showCameraLookZoneLocal;
            this.showCameraLookZoneLocal = next;
            this.callbacks.onToggleCameraLookZone?.(next);
          }
        )
        Row({ space: 6 }) {
          Text('✎')
            .fontSize(13)
            .fontColor(PG.Glacier)
          Text('视角区设置')
            .fontSize(OV_FONT_SM)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.GlacierText)
        }
        .layoutWeight(1)
        .height(34)
        .justifyContent(FlexAlign.Center)
        .borderRadius(10)
        .backgroundColor(PG.InsetBg)
        .border({ width: 1, color: PG.InsetBorder })
        .onClick(() => {
          this.showCameraLookZoneLocal = true;
          this.callbacks.onEditCameraLookZone?.();
          this.animateOut();
        })
      }
      .width('100%')
    }
    .width('100%')
    .padding(11)
    .cardStyle()

    // 4. 统一虚拟控制（虚拟手柄 / 虚拟按键）
    this.VirtualControlsCard()

    // 5. 体感助手
    if (this.hasGyroscope) {
      this.GyroAssistCard()
    }

    // 7. 硬件外设 / 按键反劫持
    if (this.keyInterceptorAvailable || this.hasUsbGamepad || this.hasConnectedGamepad) {
      Column({ space: 8 }) {
        if (this.keyInterceptorAvailable) {
          Row() {
            Image($r('app.media.ic_shield')).width(15).height(15).fillColor(PG.TextBright)
            Text(' 按键反劫持')
              .fontSize(OV_FONT_MD)
              .fontColor(PG.TextBright)
            Blank()
            Toggle({ type: ToggleType.Switch, isOn: this.keyInterceptorEnabledLocal })
              .selectedColor(PG.SwitchOn)
              .switchPointColor('#F1F5F9')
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
              .fontColor(PG.TextMedium)
            Blank()
            Text(this.isMouseEmulationActive ? '已开启 · 切换' : '已关闭 · 开启')
              .fontSize(OV_FONT_SM)
              .fontColor(PG.Glacier)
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
              .fontColor(PG.TextMedium)
            Blank()
            Text(this.isUsbDriverMode ? '已接管' : '强制接管 ›')
              .fontSize(OV_FONT_SM)
              .fontColor(this.isUsbDriverMode ? PG.Emerald : PG.Glacier)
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
      .padding(11)
      .cardStyle()
    }
  }

  @Builder
  TouchModePill(label: string, mode: string) {
    Text(label)
      .fontSize(OV_FONT_SM)
      .fontWeight(this.currentTouchMode === mode ? FontWeight.Bold : FontWeight.Medium)
      .fontColor(this.currentTouchMode === mode ? PG.GlacierDark : PG.TextMedium)
      .textAlign(TextAlign.Center)
      .layoutWeight(1)
      .height(28)
      .borderRadius(8)
      .backgroundColor(this.currentTouchMode === mode ? PG.Glacier : Color.Transparent)
      .onClick(() => {
        if (this.currentTouchMode !== mode) {
          this.currentTouchMode = mode;
          this.callbacks.onTouchModeChanged(mode);
        }
      })
  }

  // ===========================================================================
  // Tab 3 — 会话工具 (SESSION)
  // ===========================================================================
  @Builder
  SessionTabContent() {
    this.MenuSectionTitle('会话工具')

    // 1. 常用会话工具置顶：文件传输 & 解锁屏幕在前
    Column({ space: 9 }) {
      Row({ space: 8 }) {
        Row({ space: 6 }) {
          Image($r('app.media.ic_save_rounded'))
            .width(15)
            .height(15)
            .fillColor(PG.Glacier)
          Text('文件传输')
            .fontSize(OV_FONT_SM)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.TextBright)
        }
        .layoutWeight(1)
        .height(40)
        .justifyContent(FlexAlign.Center)
        .borderRadius(10)
        .backgroundColor(PG.GlacierSoftBg)
        .border({ width: 1, color: PG.GlacierSoftBorder })
        .onClick(() => {
          this.callbacks.onOpenInStreamTransfer?.();
          this.animateOut();
        })

        Row({ space: 6 }) {
          Image($r('app.media.ic_lock_key_open'))
            .width(15)
            .height(15)
            .fillColor(PG.Gold)
          Text(this.isTriggeringUnlock ? '解锁中...' : '解锁屏幕')
            .fontSize(OV_FONT_SM)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.TextBright)
        }
        .layoutWeight(1)
        .height(40)
        .justifyContent(FlexAlign.Center)
        .borderRadius(10)
        .backgroundColor(PG.InsetBg)
        .border({ width: 1, color: PG.InsetBorder })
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

      if (!this.hasAutoUnlockCredential) {
        Text('提示：可在主机详情/设置中预先配置 Windows 锁屏密码或 PIN')
          .fontSize(10)
          .fontColor(PG.TextMuted)
          .width('100%')
      }

      Row().width('100%').height(1).backgroundColor(PG.Divider)

      Row() {
        Row({ space: 6 }) {
          Text('后台保活')
            .fontSize(OV_FONT_MD)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.TextBright)
          this.HelpButton('bgKeep')
        }
        Blank()
        Toggle({ type: ToggleType.Switch, isOn: this.backgroundTaskLocal })
          .selectedColor(PG.SwitchOn)
          .switchPointColor('#F1F5F9')
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            this.backgroundTaskLocal = isOn;
            this.callbacks.onToggleBackgroundTask?.(isOn);
          })
      }
      .width('100%')
    }
    .width('100%')
    .padding(11)
    .cardStyle()

    // 2. 2 列 Bento 磁贴（自动画中画 + 断连锁主机）
    Row({ space: 8 }) {
      this.BentoFeatureTile(
        '自动画中画',
        '切后台缩成小窗',
        this.autoPipLocal,
        'pip',
        () => {
          const next = !this.autoPipLocal;
          this.autoPipLocal = next;
          this.callbacks.onToggleAutoPip?.(next);
        }
      )
      this.BentoFeatureTile(
        '断连锁主机',
        '退出自动 Win+L',
        this.lockOnDisconnectLocal,
        'lockDisc',
        () => {
          if (this.isTogglingLockOnDisconnect || !this.callbacks.onToggleLockOnDisconnect) return;
          const next = !this.lockOnDisconnectLocal;
          this.isTogglingLockOnDisconnect = true;
          this.callbacks.onToggleLockOnDisconnect(next).then((ok: boolean) => {
            if (ok) {
              this.lockOnDisconnectLocal = next;
            }
          }).catch(() => {}).finally(() => {
            this.isTogglingLockOnDisconnect = false;
          });
        }
      )
    }
    .width('100%')

    // 3. 网络保护 2 列 Bento 磁贴（弱网提醒 + 丢包保画质）
    Row({ space: 8 }) {
      this.BentoFeatureTile(
        '弱网提醒',
        '高丢包时横幅提示',
        this.networkWarningsLocal,
        'netWarn',
        () => {
          const next = !this.networkWarningsLocal;
          this.networkWarningsLocal = next;
          this.callbacks.onToggleNetworkWarnings?.(next);
        }
      )
      this.BentoFeatureTile(
        '丢包保画质',
        '避免文字突然发糊',
        this.holdQualityOnLossLocal,
        'holdQuality',
        () => {
          this.toggleHoldQualityOnLoss().catch(() => {});
        }
      )
    }
    .width('100%')

    // 4. 音频振动
    this.AudioVibrationCard()

    // 5. Sunshine 超级指令
    if (this.superCmds.length > 0) {
      this.SuperCmdCard()
    }
  }

  // ===========================================================================
  // Tab 4 — 性能浮层 (PERF)
  // ===========================================================================
  @Builder
  PerfTabContent() {
    this.MenuSectionTitle('性能浮层')

    // 1. 3 卡可视迷你预览 HUD 选择器（关闭 / 简洁 / 详细）
    Column({ space: 8 }) {
      Row() {
        Row({ space: 6 }) {
          Text('性能浮层 (HUD)')
            .fontSize(OV_FONT_MD)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.TextMedium)
          this.HelpButton('hud')
        }
        Blank()
        if (this.viewModel.overlayState.config.isLocked) {
          Text('解锁位置')
            .fontSize(OV_FONT_XS)
            .fontColor(PG.GlacierText)
            .padding({ left: 7, right: 7, top: 3, bottom: 3 })
            .borderRadius(8)
            .backgroundColor(PG.GlacierSoftBg)
            .margin({ right: 6 })
            .onClick(() => {
              this.callbacks.onUnlockOverlay?.();
            })
        }
        Text(this.getHudStatusLabel())
          .fontSize(OV_FONT_XS)
          .fontColor(PG.Glacier)
      }
      .width('100%')

      Row({ space: 7 }) {
        // Card 0: 关闭
        Column({ space: 4 }) {
          Row() {
            Row()
              .width(20)
              .height(2)
              .borderRadius(1)
              .backgroundColor('#40FFFFFF')
          }
          .width('100%')
          .height(30)
          .justifyContent(FlexAlign.Center)
          .borderRadius(7)
          .backgroundColor('#091216')
          .border({ width: 1, color: PG.InsetBorder })

          Text('关闭')
            .fontSize(OV_FONT_SM)
            .fontWeight(FontWeight.Bold)
            .fontColor(this.hudModeLocal === 'off' ? PG.GlacierText : PG.TextBright)
          Text('零遮挡')
            .fontSize(10)
            .fontColor(PG.TextMuted)
        }
        .layoutWeight(1)
        .padding(7)
        .borderRadius(12)
        .backgroundColor(this.hudModeLocal === 'off' ? PG.GlacierSoftBg : '#0AFFFFFF')
        .border({ width: 1, color: this.hudModeLocal === 'off' ? PG.Glacier : PG.CardBorder })
        .onClick(() => this.setHudMode('off'))

        // Card 1: 简洁
        Column({ space: 4 }) {
          Column() {
            Row()
              .width(34)
              .height(5)
              .borderRadius(3)
              .backgroundColor(PG.Glacier)
          }
          .width('100%')
          .height(30)
          .alignItems(HorizontalAlign.Start)
          .padding(5)
          .borderRadius(7)
          .backgroundColor('#091216')
          .border({ width: 1, color: PG.InsetBorder })

          Text('简洁')
            .fontSize(OV_FONT_SM)
            .fontWeight(FontWeight.Bold)
            .fontColor(this.hudModeLocal === 'simple' ? PG.GlacierText : PG.TextBright)
          Text('FPS·延迟')
            .fontSize(10)
            .fontColor(PG.TextMuted)
        }
        .layoutWeight(1)
        .padding(7)
        .borderRadius(12)
        .backgroundColor(this.hudModeLocal === 'simple' ? PG.GlacierSoftBg : '#0AFFFFFF')
        .border({ width: 1, color: this.hudModeLocal === 'simple' ? PG.Glacier : PG.CardBorder })
        .onClick(() => this.setHudMode('simple'))

        // Card 2: 详细（含红色 REC 呼吸圆点）
        Column({ space: 4 }) {
          Stack({ alignContent: Alignment.TopEnd }) {
            Column({ space: 3 }) {
              Row()
                .width(28)
                .height(4)
                .borderRadius(2)
                .backgroundColor(PG.Emerald)
              Row()
                .width(24)
                .height(2)
                .borderRadius(1)
                .backgroundColor(PG.Glacier)
              Row()
                .width(20)
                .height(2)
                .borderRadius(1)
                .backgroundColor(PG.Glacier)
            }
            .width('100%')
            .height('100%')
            .alignItems(HorizontalAlign.Start)
            .padding(5)

            Circle()
              .width(6)
              .height(6)
              .fill(PG.RecDot)
              .margin({ top: 4, right: 4 })
          }
          .width('100%')
          .height(30)
          .borderRadius(7)
          .backgroundColor('#091216')
          .border({ width: 1, color: PG.InsetBorder })

          Text('详细')
            .fontSize(OV_FONT_SM)
            .fontWeight(FontWeight.Bold)
            .fontColor(this.hudModeLocal === 'detailed' ? PG.GlacierText : PG.TextBright)
          Text('全链路日志')
            .fontSize(10)
            .fontColor(PG.TextMuted)
        }
        .layoutWeight(1)
        .padding(7)
        .borderRadius(12)
        .backgroundColor(this.hudModeLocal === 'detailed' ? PG.GlacierSoftBg : '#0AFFFFFF')
        .border({ width: 1, color: this.hudModeLocal === 'detailed' ? PG.Glacier : PG.CardBorder })
        .onClick(() => this.setHudMode('detailed'))
      }
      .width('100%')

      Text('关闭：远端画面零遮挡（排查卡顿时可切到「详细」）')
        .fontSize(OV_FONT_XS)
        .fontColor(PG.TextMuted)
        .width('100%')
    }
    .width('100%')
    .padding(11)
    .cardStyle()

    // 2. 实时会话遥测摘要卡
    Column({ space: 6 }) {
      Row() {
        Text('帧率 / 码率')
          .fontSize(OV_FONT_SM)
          .fontColor(PG.TextMuted)
        Blank()
        Text(`${Math.round(this.viewModel.performanceStats?.fps ?? this.viewModel.streamConfig?.fps ?? 0)} FPS · ${this.formatBitrate(this.currentBitrate)}`)
          .fontSize(OV_FONT_SM)
          .fontWeight(FontWeight.Medium)
          .fontColor(PG.Emerald)
      }
      .width('100%')

      Row() {
        Text('网络延迟 / 解码')
          .fontSize(OV_FONT_SM)
          .fontColor(PG.TextMuted)
        Blank()
        Text(`${Math.round(this.viewModel.performanceStats?.networkLatency ?? 0)} ms · ${(this.viewModel.performanceStats?.latency ?? 0).toFixed(1)} ms`)
          .fontSize(OV_FONT_SM)
          .fontColor(PG.TextBright)
      }
      .width('100%')

      Row() {
        Text('丢包 / 丢帧')
          .fontSize(OV_FONT_SM)
          .fontColor(PG.TextMuted)
        Blank()
        Text(`${(this.viewModel.performanceStats?.packetLoss ?? 0).toFixed(1)}% · ${this.viewModel.performanceStats?.droppedFrames ?? 0}`)
          .fontSize(OV_FONT_SM)
          .fontColor(PG.TextBright)
      }
      .width('100%')
    }
    .width('100%')
    .padding(11)
    .cardStyle()
  }

  // ===========================================================================
  // 复用子卡片（快捷键 / 自定义按键 / 虚拟手柄 / 体感 / 码率 / 音频振动 / 超级指令）
  // ===========================================================================
  @Builder
  ShortcutCard() {
    Column({ space: 8 }) {
      Row() {
        Image($r('app.media.ic_lightning')).width(14).height(14).fillColor(PG.Glacier)
        Text(' 快捷键')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Medium)
          .fontColor(PG.TextBright)
        Blank()
        Text(this.isEditMode ? '✓' : '✎')
          .fontSize(12)
          .fontColor(this.isEditMode ? PG.Emerald : PG.GlacierText)
          .fontWeight(FontWeight.Bold)
          .width(24)
          .height(24)
          .textAlign(TextAlign.Center)
          .borderRadius(12)
          .backgroundColor(this.isEditMode ? PG.EmeraldBg : PG.GlacierSoftBg)
          .margin({ right: 6 })
          .onClick(() => { this.isEditMode = !this.isEditMode; })
        Text('＋')
          .fontSize(14)
          .fontColor(PG.GlacierText)
          .fontWeight(FontWeight.Bold)
          .width(24)
          .height(24)
          .textAlign(TextAlign.Center)
          .borderRadius(12)
          .backgroundColor(PG.GlacierSoftBg)
          .onClick(() => this.showAddShortcutMenu())
      }
      .width('100%')

      Flex({ wrap: FlexWrap.Wrap, justifyContent: FlexAlign.Start }) {
        ForEach(BUILTIN_SHORTCUTS, (item: BuiltinShortcutItem, index: number) => {
          Text(item.label)
            .fontSize(OV_FONT_XS)
            .fontWeight(FontWeight.Medium)
            .fontColor(index === 0 ? PG.GlacierText : PG.TextBright)
            .padding({ left: 10, right: 10, top: 6, bottom: 6 })
            .borderRadius(10)
            .backgroundColor(index === 0 ? PG.GlacierSoftBg : PG.InsetBg)
            .border({ width: 1, color: index === 0 ? PG.GlacierSoftBorder : PG.InsetBorder })
            .margin({ right: 6, bottom: 6 })
            .onClick(() => {
              this.sendKeys(item.keys);
              this.animateOut();
            })
        }, (item: BuiltinShortcutItem) => item.label)
      }
      .width('100%')

      if (this.shortcuts.length > 0) {
        Row().width('100%').height(1).backgroundColor(PG.Divider)
        Flex({ wrap: FlexWrap.Wrap, justifyContent: FlexAlign.Start }) {
          ForEach(this.shortcuts, (shortcut: Shortcut) => {
            this.ShortcutPill(shortcut)
          }, (shortcut: Shortcut) => shortcut.id)
        }
        .width('100%')
      }
    }
    .width('100%')
    .padding(11)
    .cardStyle()
  }

  @Builder
  ShortcutPill(shortcut: Shortcut) {
    Stack({ alignContent: Alignment.TopEnd }) {
      Row() {
        if (shortcut.icon) {
          Text(shortcut.icon).fontSize(OV_FONT_SM).margin({ right: 4 })
        }
        Text(shortcut.name).fontSize(OV_FONT_SM).fontColor(PG.TextBright)
      }
      .height(26)
      .alignItems(VerticalAlign.Center)
      .padding({ left: 10, right: this.isEditMode ? 14 : 10 })
      .backgroundColor(this.shortcutSurfaceColor(shortcut.color || '#8EC5D0'))
      .border({
        width: this.isEditMode && this.dragOverIndex === this.shortcuts.indexOf(shortcut) ? 2 : 1,
        color: this.isEditMode && this.dragOverIndex === this.shortcuts.indexOf(shortcut)
          ? PG.Emerald
          : this.shortcutBorderColor(shortcut.color || '#8EC5D0')
      })
      .borderRadius(11)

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
  VirtualControlsCard() {
    Column({ space: 8 }) {
      // 统一标题与总开关
      Row() {
        Row({ space: 6 }) {
          Image($r('app.media.ic_game_controller')).width(15).height(15).fillColor(PG.Glacier)
          Text('虚拟手柄与按键')
            .fontSize(OV_FONT_MD)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.TextBright)
          this.HelpButton('gamepad')
        }
        Blank()
        Toggle({ type: ToggleType.Switch, isOn: this.showControllerLocal || this.showCustomKeysLocal })
          .selectedColor(PG.SwitchOn)
          .switchPointColor('#F1F5F9')
          .width(40)
          .height(22)
          .onChange((isOn: boolean) => {
            if (!isOn) {
              if (this.viewModel.showController) {
                this.viewModel.toggleController();
              }
              this.showControllerLocal = false;
              if (this.showCustomKeysLocal) {
                this.showCustomKeysLocal = false;
                this.callbacks.onToggleCustomKeys?.();
              }
              ToastQueue.show({ message: '虚拟手柄 / 虚拟按键 · 已关闭', duration: 1500 });
            } else if (this.virtualControlMode === 'gamepad') {
              if (!this.viewModel.showController) {
                this.viewModel.toggleController();
              }
              this.showControllerLocal = this.viewModel.showController;
              if (this.showCustomKeysLocal) {
                this.showCustomKeysLocal = false;
                this.callbacks.onToggleCustomKeys?.();
              }
            } else {
              if (this.viewModel.showController) {
                this.viewModel.toggleController();
              }
              this.showControllerLocal = false;
              if (!this.showCustomKeysLocal) {
                this.showCustomKeysLocal = true;
                this.callbacks.onToggleCustomKeys?.();
              }
            }
          })
      }
      .width('100%')

      // 分段切换：虚拟手柄 / 虚拟按键
      Row({ space: 4 }) {
        Text('虚拟手柄')
          .fontSize(OV_FONT_SM)
          .fontWeight(this.virtualControlMode === 'gamepad' ? FontWeight.Bold : FontWeight.Medium)
          .fontColor(this.virtualControlMode === 'gamepad' ? PG.GlacierDark : PG.TextMedium)
          .textAlign(TextAlign.Center)
          .layoutWeight(1)
          .height(28)
          .borderRadius(8)
          .backgroundColor(this.virtualControlMode === 'gamepad' ? PG.Glacier : Color.Transparent)
          .onClick(() => {
            this.virtualControlMode = 'gamepad';
            if (this.showCustomKeysLocal) {
              this.showCustomKeysLocal = false;
              this.callbacks.onToggleCustomKeys?.();
            }
            if (!this.viewModel.showController) {
              this.viewModel.toggleController();
            }
            this.showControllerLocal = this.viewModel.showController;
          })

        Text('虚拟按键')
          .fontSize(OV_FONT_SM)
          .fontWeight(this.virtualControlMode === 'keys' ? FontWeight.Bold : FontWeight.Medium)
          .fontColor(this.virtualControlMode === 'keys' ? PG.GlacierDark : PG.TextMedium)
          .textAlign(TextAlign.Center)
          .layoutWeight(1)
          .height(28)
          .borderRadius(8)
          .backgroundColor(this.virtualControlMode === 'keys' ? PG.Glacier : Color.Transparent)
          .onClick(() => {
            this.virtualControlMode = 'keys';
            if (this.viewModel.showController) {
              this.viewModel.toggleController();
            }
            this.showControllerLocal = false;
            if (!this.showCustomKeysLocal) {
              this.showCustomKeysLocal = true;
              this.callbacks.onToggleCustomKeys?.();
            }
          })
      }
      .width('100%')
      .padding(3)
      .borderRadius(10)
      .backgroundColor(PG.InsetBg)

      if (this.virtualControlMode === 'gamepad' && this.showControllerLocal) {
        // 预设方案选择
        if (this.gamepadPresets.length > 0) {
          Column({ space: 4 }) {
            Text('预设方案').fontSize(OV_FONT_XS).fontColor(PG.TextMuted)
            Scroll() {
              Row({ space: 6 }) {
                ForEach(this.gamepadPresets, (preset: VirtualControlPresetRecord) => {
                  Text(parseGamepadPresetData(preset.data) ? preset.name : `⚠ ${preset.name}`)
                    .fontSize(OV_FONT_XS)
                    .fontWeight(preset.id === this.activeGamepadPresetId ? FontWeight.Bold : FontWeight.Medium)
                    .fontColor(
                      !parseGamepadPresetData(preset.data)
                        ? PG.CoralText
                        : (preset.id === this.activeGamepadPresetId ? PG.GlacierDark : PG.TextMedium)
                    )
                    .padding({ left: 10, right: 10, top: 4, bottom: 4 })
                    .borderRadius(9)
                    .backgroundColor(
                      !parseGamepadPresetData(preset.data)
                        ? PG.CoralBg
                        : (preset.id === this.activeGamepadPresetId ? PG.Glacier : PG.InsetBg)
                    )
                    .onClick(async () => {
                      const parsed = parseGamepadPresetData(preset.data);
                      if (!parsed) {
                        try {
                          const res = await this.getUIContext().getPromptAction().showDialog({
                            title: '预设数据损坏',
                            message: `虚拟手柄预设「${preset.name}」数据解析失败，无法应用。是否删除此损坏预设？`,
                            buttons: [
                              { text: '保留', color: '#8CA3AA' },
                              { text: '删除损坏项', color: '#FF5A5F' }
                            ]
                          });
                          if (res.index === 1) {
                            await VirtualControlPresetStore.remove('gamepad', preset.id);
                            this.gamepadPresets = await VirtualControlPresetStore.list('gamepad');
                            this.activeGamepadPresetId = await VirtualControlPresetStore.getActiveId('gamepad');
                            ToastQueue.show({ message: `已删除损坏预设「${preset.name}」`, duration: 1800 });
                          }
                        } catch (_dlgErr) {
                          // ignore
                        }
                        return;
                      }
                      this.activeGamepadPresetId = preset.id;
                      this.controllerScaleLocal = parsed.scale;
                      this.controllerOpacityLocal = parsed.opacity;
                      this.callbacks.onControllerScaleChange?.(parsed.scale);
                      this.callbacks.onControllerOpacityChange?.(parsed.opacity);
                      await VirtualControlPresetStore.setActiveId('gamepad', preset.id);
                      this.callbacks.onApplyGamepadPreset?.(preset.id, parsed.mirrorX);
                    })
                }, (preset: VirtualControlPresetRecord) => preset.id)
              }
            }
            .scrollable(ScrollDirection.Horizontal)
            .scrollBar(BarState.Off)
            .width('100%')
          }
          .width('100%')
          .alignItems(HorizontalAlign.Start)
        }

        this.VirtualControllerControls()
      } else if (this.virtualControlMode === 'keys') {
        this.CustomKeyControls()
      }
    }
    .width('100%')
    .padding(11)
    .cardStyle()
  }

  @Builder
  CustomKeyControls() {
    if (this.keysPresets.length > 0) {
      Column({ space: 4 }) {
        Text('热门 3D 游戏预设').fontSize(OV_FONT_XS).fontColor(PG.TextMuted)
        Scroll() {
          Row({ space: 6 }) {
            ForEach(this.keysPresets, (preset: VirtualControlPresetRecord) => {
              Text(preset.name)
                .fontSize(OV_FONT_XS)
                .fontWeight(preset.id === this.activeKeysPresetId ? FontWeight.Bold : FontWeight.Medium)
                .fontColor(preset.id === this.activeKeysPresetId ? PG.GlacierDark : PG.TextMedium)
                .padding({ left: 10, right: 10, top: 4, bottom: 4 })
                .borderRadius(9)
                .backgroundColor(preset.id === this.activeKeysPresetId ? PG.Glacier : PG.InsetBg)
                .onClick(async () => {
                  const parsed = parseKeysPresetData(preset.data);
                  if (!parsed) return;
                  this.activeKeysPresetId = preset.id;
                  this.showVirtualWasdLocal = parsed.wasdEnabled;
                  this.showCameraLookZoneLocal = true;
                  this.cameraLookZoneModeLocal = parsed.cameraLookZone.mode;
                  await VirtualControlPresetStore.setActiveId('keys', preset.id);
                  this.callbacks.onApplyKeysPreset?.(preset.id);
                })
            }, (preset: VirtualControlPresetRecord) => preset.id)
          }
        }
        .scrollable(ScrollDirection.Horizontal)
        .scrollBar(BarState.Off)
        .width('100%')
      }
      .width('100%')
      .alignItems(HorizontalAlign.Start)
    }

    if (this.customKeyProfileNames.length > 0) {
      Column({ space: 4 }) {
        Text('预设方案').fontSize(OV_FONT_XS).fontColor(PG.TextMuted)
        Scroll() {
          Row({ space: 6 }) {
            ForEach(this.customKeyProfileNames, (name: string) => {
              Text(name)
                .fontSize(OV_FONT_XS)
                .fontWeight(name === this.customKeyActiveProfile ? FontWeight.Bold : FontWeight.Medium)
                .fontColor(name === this.customKeyActiveProfile ? PG.GlacierDark : PG.TextMedium)
                .padding({ left: 10, right: 10, top: 4, bottom: 4 })
                .borderRadius(9)
                .backgroundColor(name === this.customKeyActiveProfile ? PG.Glacier : PG.InsetBg)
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
      .width('100%')
      .alignItems(HorizontalAlign.Start)
    }

    Row({ space: 6 }) {
      Text('编辑布局')
        .fontSize(OV_FONT_XS)
        .fontWeight(FontWeight.Medium)
        .fontColor(PG.GlacierText)
        .textAlign(TextAlign.Center)
        .layoutWeight(1)
        .padding({ top: 6, bottom: 6 })
        .borderRadius(9)
        .backgroundColor(PG.GlacierSoftBg)
        .border({ width: 1, color: PG.GlacierSoftBorder })
        .onClick(() => {
          this.callbacks.onEditCustomKeys?.();
          this.animateOut();
        })
      Text('导出')
        .fontSize(OV_FONT_XS)
        .fontWeight(FontWeight.Medium)
        .fontColor(PG.TextBright)
        .textAlign(TextAlign.Center)
        .layoutWeight(1)
        .padding({ top: 6, bottom: 6 })
        .borderRadius(9)
        .backgroundColor(PG.InsetBg)
        .border({ width: 1, color: PG.InsetBorder })
        .onClick(() => {
          this.callbacks.onExportCustomKeys?.();
          this.animateOut();
        })
      Text('导入')
        .fontSize(OV_FONT_XS)
        .fontWeight(FontWeight.Medium)
        .fontColor(PG.TextBright)
        .textAlign(TextAlign.Center)
        .layoutWeight(1)
        .padding({ top: 6, bottom: 6 })
        .borderRadius(9)
        .backgroundColor(PG.InsetBg)
        .border({ width: 1, color: PG.InsetBorder })
        .onClick(() => {
          this.callbacks.onImportCustomKeys?.();
          this.animateOut();
        })
    }
    .width('100%')
  }

  @Builder
  VirtualControllerControls() {
    Row() {
      Text('触摸穿透').fontSize(OV_FONT_SM).fontColor(PG.TextMedium)
      Blank()
      Toggle({ type: ToggleType.Switch, isOn: this.touchPassthroughLocal })
        .selectedColor(PG.SwitchOn)
        .switchPointColor('#F1F5F9')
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
        Text('透明度').fontSize(OV_FONT_SM).fontColor(PG.TextMedium)
        Blank()
        Text(`${Math.round(this.controllerOpacityLocal * 100)}%`)
          .fontSize(OV_FONT_SM)
          .fontColor(PG.Glacier)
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
        .blockColor(PG.Glacier)
        .trackColor(PG.Track)
        .selectedColor(PG.Glacier)
        .sliderInteractionMode(SliderInteraction.SLIDE_ONLY)
        .onChange((value: number) => {
          this.controllerOpacityLocal = value / 100;
          this.callbacks.onControllerOpacityChange?.(this.controllerOpacityLocal);
        })
    }
    .width('100%')

    Column({ space: 2 }) {
      Row() {
        Text('大小').fontSize(OV_FONT_SM).fontColor(PG.TextMedium)
        Blank()
        Text(`${Math.round(this.controllerScaleLocal * 100)}%`)
          .fontSize(OV_FONT_SM)
          .fontColor(PG.Glacier)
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
        .blockColor(PG.Glacier)
        .trackColor(PG.Track)
        .selectedColor(PG.Glacier)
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
        .fontColor(PG.GlacierText)
        .backgroundColor(PG.GlacierSoftBg)
        .border({ width: 1, color: PG.GlacierSoftBorder })
        .borderRadius(9)
        .onClick(() => {
          this.callbacks.onEditGamepadPosition?.();
          this.animateOut();
        })

      Button('重置位置')
        .layoutWeight(1)
        .height(34)
        .fontSize(OV_FONT_SM)
        .fontColor(PG.TextMedium)
        .backgroundColor(PG.InsetBg)
        .border({ width: 1, color: PG.InsetBorder })
        .borderRadius(9)
        .onClick(() => {
          this.callbacks.onResetGamepadPosition?.();
        })
    }
    .width('100%')
    .padding({ top: 2 })
  }

  @Builder
  CustomKeyCard() {
    Column({ space: 8 }) {
      Row() {
        Image($r('app.media.ic_crown')).width(14).height(14).fillColor(PG.Gold)
        Text(' 自定义虚拟按键')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Medium)
          .fontColor(PG.TextBright)
        Blank()
        Toggle({ type: ToggleType.Switch, isOn: this.showCustomKeysLocal })
          .selectedColor(PG.SwitchOn)
          .switchPointColor('#F1F5F9')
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
                .fontSize(OV_FONT_XS)
                .fontWeight(name === this.customKeyActiveProfile ? FontWeight.Bold : FontWeight.Medium)
                .fontColor(name === this.customKeyActiveProfile ? PG.GlacierDark : PG.TextMedium)
                .padding({ left: 10, right: 10, top: 4, bottom: 4 })
                .borderRadius(9)
                .backgroundColor(name === this.customKeyActiveProfile ? PG.Glacier : PG.InsetBg)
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

      Row({ space: 6 }) {
        Text('编辑布局')
          .fontSize(OV_FONT_XS)
          .fontWeight(FontWeight.Medium)
          .fontColor(PG.GlacierText)
          .textAlign(TextAlign.Center)
          .layoutWeight(1)
          .padding({ top: 6, bottom: 6 })
          .borderRadius(9)
          .backgroundColor(PG.GlacierSoftBg)
          .border({ width: 1, color: PG.GlacierSoftBorder })
          .onClick(() => {
            this.callbacks.onEditCustomKeys?.();
            this.animateOut();
          })
        Text('导出')
          .fontSize(OV_FONT_XS)
          .fontWeight(FontWeight.Medium)
          .fontColor(PG.TextBright)
          .textAlign(TextAlign.Center)
          .layoutWeight(1)
          .padding({ top: 6, bottom: 6 })
          .borderRadius(9)
          .backgroundColor(PG.InsetBg)
          .border({ width: 1, color: PG.InsetBorder })
          .onClick(() => {
            this.callbacks.onExportCustomKeys?.();
            this.animateOut();
          })
        Text('导入')
          .fontSize(OV_FONT_XS)
          .fontWeight(FontWeight.Medium)
          .fontColor(PG.TextBright)
          .textAlign(TextAlign.Center)
          .layoutWeight(1)
          .padding({ top: 6, bottom: 6 })
          .borderRadius(9)
          .backgroundColor(PG.InsetBg)
          .border({ width: 1, color: PG.InsetBorder })
          .onClick(() => {
            this.callbacks.onImportCustomKeys?.();
            this.animateOut();
          })
      }
      .width('100%')
    }
    .width('100%')
    .padding(11)
    .cardStyle()
  }

  @Builder
  VirtualControllerCard() {
    Column({ space: 8 }) {
      Row() {
        Row({ space: 6 }) {
          Image($r('app.media.ic_game_controller')).width(15).height(15).fillColor(PG.Glacier)
          Text('虚拟手柄')
            .fontSize(OV_FONT_MD)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.TextBright)
          this.HelpButton('gamepad')
        }
        Blank()
        Toggle({ type: ToggleType.Switch, isOn: this.showControllerLocal })
          .selectedColor(PG.SwitchOn)
          .switchPointColor('#F1F5F9')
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
          Text('触摸穿透').fontSize(OV_FONT_SM).fontColor(PG.TextMedium)
          Blank()
          Toggle({ type: ToggleType.Switch, isOn: this.touchPassthroughLocal })
            .selectedColor(PG.SwitchOn)
            .switchPointColor('#F1F5F9')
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
            Text('透明度').fontSize(OV_FONT_SM).fontColor(PG.TextMedium)
            Blank()
            Text(`${Math.round(this.controllerOpacityLocal * 100)}%`)
              .fontSize(OV_FONT_SM)
              .fontColor(PG.Glacier)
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
            .blockColor(PG.Glacier)
            .trackColor(PG.Track)
            .selectedColor(PG.Glacier)
            .sliderInteractionMode(SliderInteraction.SLIDE_ONLY)
            .onChange((value: number) => {
              this.controllerOpacityLocal = value / 100;
              this.callbacks.onControllerOpacityChange?.(this.controllerOpacityLocal);
            })
        }
        .width('100%')

        Column({ space: 2 }) {
          Row() {
            Text('大小').fontSize(OV_FONT_SM).fontColor(PG.TextMedium)
            Blank()
            Text(`${Math.round(this.controllerScaleLocal * 100)}%`)
              .fontSize(OV_FONT_SM)
              .fontColor(PG.Glacier)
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
            .blockColor(PG.Glacier)
            .trackColor(PG.Track)
            .selectedColor(PG.Glacier)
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
            .fontColor(PG.GlacierText)
            .backgroundColor(PG.GlacierSoftBg)
            .border({ width: 1, color: PG.GlacierSoftBorder })
            .borderRadius(9)
            .onClick(() => {
              this.callbacks.onEditGamepadPosition?.();
              this.animateOut();
            })

          Button('重置位置')
            .layoutWeight(1)
            .height(34)
            .fontSize(OV_FONT_SM)
            .fontColor(PG.TextMedium)
            .backgroundColor(PG.InsetBg)
            .border({ width: 1, color: PG.InsetBorder })
            .borderRadius(9)
            .onClick(() => {
              this.callbacks.onResetGamepadPosition?.();
            })
        }
        .width('100%')
        .padding({ top: 2 })
      }
    }
    .width('100%')
    .padding(11)
    .cardStyle()
  }

  @Builder
  GyroAssistCard() {
    Column({ space: 8 }) {
      Row() {
        Image($r('app.media.ic_game_controller')).width(15).height(15).fillColor(PG.Glacier)
        Text(' 体感助手 (陀螺仪)')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Medium)
          .fontColor(PG.TextBright)
        Blank()
        Toggle({ type: ToggleType.Switch, isOn: this.gyroEnabled })
          .selectedColor(PG.SwitchOn)
          .switchPointColor('#F1F5F9')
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
        Row({ space: 8 }) {
          Text('映射目标').fontSize(OV_FONT_SM).fontColor(PG.TextMedium)
          Blank()
          this.GyroTargetButton('手柄右摇杆', GYRO_TARGET_RIGHT_STICK)
          this.GyroTargetButton('电脑鼠标', GYRO_TARGET_MOUSE)
        }
        .width('100%')
        .alignItems(VerticalAlign.Center)

        Column({ space: 2 }) {
          Row() {
            Text('灵敏度').fontSize(OV_FONT_SM).fontColor(PG.TextMedium)
            Blank()
            Text(`${this.gyroSensitivity.toFixed(1)}x`).fontSize(OV_FONT_SM).fontColor(PG.Glacier)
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
            .blockColor(PG.Glacier)
            .trackColor(PG.Track)
            .selectedColor(PG.Glacier)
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
          this.GyroInvertButton('X 反转', this.gyroInvertX, () => {
            this.gyroInvertX = !this.gyroInvertX;
            GyroAssistService.getInstance().setInvertX(this.gyroInvertX);
            this.saveGyroSetting(SettingsKeys.GYRO_INVERT_X, this.gyroInvertX);
          })
          this.GyroInvertButton('Y 反转', this.gyroInvertY, () => {
            this.gyroInvertY = !this.gyroInvertY;
            GyroAssistService.getInstance().setInvertY(this.gyroInvertY);
            this.saveGyroSetting(SettingsKeys.GYRO_INVERT_Y, this.gyroInvertY);
          })
        }
        .width('100%')
        .justifyContent(FlexAlign.Center)

        if (this.gyroTargetMode !== GYRO_TARGET_MOUSE) {
          Row({ space: 8 }) {
            this.ActivationButton('始终', GYRO_ACTIVATION_ALWAYS)
            this.ActivationButton('LT', GYRO_ACTIVATION_LT)
            this.ActivationButton('RT', GYRO_ACTIVATION_RT)
          }
          .width('100%')
          .justifyContent(FlexAlign.Center)
        }
      }
    }
    .width('100%')
    .padding(11)
    .cardStyle()
  }

  @Builder
  GyroTargetButton(label: string, mode: string) {
    Text(label)
      .fontSize(OV_FONT_SM)
      .fontWeight(this.gyroTargetMode === mode ? FontWeight.Bold : FontWeight.Normal)
      .fontColor(this.gyroTargetMode === mode ? PG.GlacierDark : PG.TextMedium)
      .padding({ left: 12, right: 12, top: 5, bottom: 5 })
      .borderRadius(9)
      .backgroundColor(this.gyroTargetMode === mode ? PG.Glacier : PG.InsetBg)
      .border({ width: 1, color: this.gyroTargetMode === mode ? PG.Glacier : PG.InsetBorder })
      .onClick(() => {
        this.gyroTargetMode = mode;
        GyroAssistService.getInstance().setTargetMode(mode);
        this.saveGyroSetting(GYRO_TARGET_PREF_KEY, mode);
      })
  }

  @Builder
  GyroInvertButton(label: string, active: boolean, onToggle: () => void) {
    Text(label)
      .fontSize(OV_FONT_SM)
      .fontWeight(active ? FontWeight.Bold : FontWeight.Normal)
      .fontColor(active ? PG.GlacierDark : PG.TextMedium)
      .padding({ left: 14, right: 14, top: 5, bottom: 5 })
      .borderRadius(9)
      .backgroundColor(active ? PG.Glacier : PG.InsetBg)
      .border({ width: 1, color: active ? PG.Glacier : PG.InsetBorder })
      .onClick(() => {
        onToggle();
      })
  }

  @Builder
  ActivationButton(label: string, key: number) {
    Text(label)
      .fontSize(OV_FONT_SM)
      .fontWeight(this.gyroActivationKey === key ? FontWeight.Bold : FontWeight.Normal)
      .fontColor(this.gyroActivationKey === key ? PG.GlacierDark : PG.TextMedium)
      .padding({ left: 14, right: 14, top: 5, bottom: 5 })
      .borderRadius(9)
      .backgroundColor(this.gyroActivationKey === key ? PG.Glacier : PG.InsetBg)
      .border({ width: 1, color: this.gyroActivationKey === key ? PG.Glacier : PG.InsetBorder })
      .onClick(() => {
        this.gyroActivationKey = key;
        GyroAssistService.getInstance().setActivationKey(key);
        this.saveGyroSetting(SettingsKeys.GYRO_ACTIVATION_KEY, key);
      })
  }

  @Builder
  BitrateCard() {
    Column({ space: 8 }) {
      Row() {
        Row({ space: 6 }) {
          Text('动态码率')
            .fontSize(OV_FONT_MD)
            .fontWeight(FontWeight.Medium)
            .fontColor(PG.TextMedium)
          this.HelpButton('bitrate')
        }
        Blank()
        Text(this.abrEnabled ? `自动 · ${this.formatBitrate(this.currentBitrate)}` : this.formatBitrate(this.currentBitrate))
          .fontSize(OV_FONT_SM)
          .fontColor(PG.TextBright)
          .fontWeight(FontWeight.Bold)
      }
      .width('100%')

      // 4 档快速胶囊（自动 / 15M / 35M / 80M）
      Row({ space: 4 }) {
        ForEach(BITRATE_PRESETS, (preset: string) => {
          Text(preset)
            .fontSize(OV_FONT_SM)
            .fontWeight(this.getActiveBitratePreset() === preset ? FontWeight.Bold : FontWeight.Medium)
            .fontColor(this.getActiveBitratePreset() === preset ? PG.GlacierDark : PG.TextMedium)
            .textAlign(TextAlign.Center)
            .layoutWeight(1)
            .padding({ top: 6, bottom: 6 })
            .borderRadius(8)
            .backgroundColor(this.getActiveBitratePreset() === preset ? PG.Glacier : Color.Transparent)
            .onClick(() => {
              this.selectBitratePreset(preset).catch(() => {});
            })
        }, (preset: string) => preset)
      }
      .width('100%')
      .padding(3)
      .borderRadius(11)
      .backgroundColor(PG.InsetBg)
      .border({ width: 1, color: PG.InsetBorder })

      if (!this.abrEnabled) {
        Slider({
          value: this.bitrateSliderValue,
          min: 0,
          max: 1995,
          step: 1,
          style: SliderStyle.OutSet
        })
          .width('100%')
          .blockColor(PG.Glacier)
          .trackColor(PG.Track)
          .selectedColor(PG.Glacier)
          .sliderInteractionMode(SliderInteraction.SLIDE_ONLY)
          .onChange((value: number, mode: SliderChangeMode) => {
            this.bitrateSliderValue = value;
            if (mode === SliderChangeMode.End || mode === SliderChangeMode.Click) {
              this.applyBitrateChange();
            }
          })

        Row() {
          Text('0.5 Mbps').fontSize(OV_FONT_XS).fontColor(PG.TextMuted)
          Blank()
          Text(this.isAdjustingBitrate ? '调整中...' : this.formatBitrate(this.sliderValueToBitrate(this.bitrateSliderValue)))
            .fontSize(OV_FONT_SM)
            .fontColor(PG.Glacier)
            .fontWeight(FontWeight.Bold)
          Blank()
          Text('200 Mbps').fontSize(OV_FONT_XS).fontColor(PG.TextMuted)
        }
        .width('100%')
      }
    }
    .width('100%')
    .padding(11)
    .cardStyle()
  }

  @Builder
  AudioVibrationCard() {
    Column({ space: 7 }) {
      Row() {
        Image($r('app.media.ic_pulse')).width(14).height(14).fillColor(PG.Glacier)
        Text(' 音频振动')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Medium)
          .fontColor(PG.TextBright)
        Blank()
        Toggle({ type: ToggleType.Switch, isOn: this.audioVibrationEnabled })
          .selectedColor(PG.SwitchOn)
          .switchPointColor('#F1F5F9')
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
          Text('强度').fontSize(OV_FONT_SM).fontColor(PG.TextMedium)
          Blank()
          Text(`${this.audioVibrationStrength}%`).fontSize(OV_FONT_SM).fontColor(PG.Glacier)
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
          .blockColor(PG.Glacier)
          .trackColor(PG.Track)
          .selectedColor(PG.Glacier)
          .sliderInteractionMode(SliderInteraction.SLIDE_ONLY)
          .onChange((value: number, mode: SliderChangeMode) => {
            this.audioVibrationStrength = Math.max(10, Math.min(100, Math.round(value / 5) * 5));
            const persist = mode === SliderChangeMode.End || mode === SliderChangeMode.Click;
            this.applyAudioVibrationSettings(persist);
          })
      }
    }
    .width('100%')
    .padding(11)
    .cardStyle()
  }

  @Builder
  AudioVibrationSceneButton(label: string, sceneMode: string) {
    Text(label)
      .fontSize(OV_FONT_SM)
      .fontWeight(this.audioVibrationSceneMode === sceneMode ? FontWeight.Bold : FontWeight.Normal)
      .fontColor(this.audioVibrationSceneMode === sceneMode ? PG.GlacierDark : PG.TextMedium)
      .textAlign(TextAlign.Center)
      .layoutWeight(1)
      .padding({ top: 6, bottom: 6 })
      .borderRadius(9)
      .backgroundColor(this.audioVibrationSceneMode === sceneMode ? PG.Glacier : PG.InsetBg)
      .border({ width: 1, color: this.audioVibrationSceneMode === sceneMode ? PG.Glacier : PG.InsetBorder })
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
        Image($r('app.media.ic_crosshair')).width(14).height(14).fillColor(PG.Glacier)
        Text(' 服务端预设指令')
          .fontSize(OV_FONT_MD)
          .fontWeight(FontWeight.Medium)
          .fontColor(PG.TextBright)
      }
      .width('100%')

      Flex({ wrap: FlexWrap.Wrap, justifyContent: FlexAlign.Start }) {
        ForEach(this.superCmds, (cmd: SuperCmd) => {
          Text(cmd.name)
            .fontSize(OV_FONT_SM)
            .fontColor(PG.TextBright)
            .padding({ left: 10, right: 10, top: 6, bottom: 6 })
            .borderRadius(10)
            .backgroundColor(PG.InsetBg)
            .border({ width: 1, color: PG.InsetBorder })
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
    .padding(11)
    .cardStyle()
  }
}
