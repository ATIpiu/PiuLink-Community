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
 * 串流页面
 * 
 * 显示远程游戏画面并处理用户输入
 */
import { LengthMetrics } from '@kit.ArkUI';
import { SuppressWarnings, SuppressWarningsType } from '@ohos.annotation';
import { AppNav } from '../common/AppNav';
import { StreamPageParams } from '../common/PageParams';
import { display, window } from '@kit.ArkUI';
import { getDisplayRequestHz } from '../utils/DisplayFrameRate';
import { promptAction } from '@kit.ArkUI';
import { common, abilityAccessCtrl, bundleManager, Permissions } from '@kit.AbilityKit';
import { pasteboard } from '@kit.BasicServicesKit';
import { displaySync } from '@kit.ArkGraphics2D';
import { VirtualControllerOverlay } from '../components/virtual/VirtualController';
import { PerformanceOverlay } from '../components/PerformanceOverlay';
import { OptionPickerDialog, OptionPickerDialogConfig } from '../components/dialogs/OptionPickerDialog';
import { GameMenuDialog, GameMenuCallbacks, StreamDisplayItem } from '../components/dialogs/GameMenuDialog';
import { InStreamTransferDialog } from '../components/dialogs/InStreamTransferDialog';
import { BottomBarShortcutDialog, CustomBottomShortcut } from '../components/dialogs/BottomBarShortcutDialog';
import { StreamMenuManager } from '../components/StreamMenuManager';
import { StreamViewModel, TouchMode, StreamConnectionState } from '../viewmodel/StreamViewModel';
import { TouchInputHandler, TouchInputMode } from '../service/input/TouchInputHandler';
import { TouchpadZoneGeometry, TouchpadZoneRect } from '../service/input/TouchpadZoneGeometry';
import {
  DS5_TOUCH_FEEDBACK_CANCEL,
  DS5_TOUCH_FEEDBACK_CLICK_DOWN,
  DS5_TOUCH_FEEDBACK_CLICK_UP,
  DS5_TOUCH_FEEDBACK_DOWN,
  DS5_TOUCH_FEEDBACK_MOVE,
  DS5_TOUCH_FEEDBACK_UP,
  Ds5TouchpadFeedback,
  TouchEventCoordinateSpace
} from '../service/input/Ds5TouchpadGestureHandler';
import { StreamWindowManager, DisplaySize } from '../service/streaming/StreamWindowManager';
import { ShortcutManager, Shortcut } from '../components/ShortcutManager';
import { pickRandomConnectingTip } from '../components/StreamConnectingTips';
import { ShortcutEditorDialog, ShortcutEditData } from '../components/dialogs/ShortcutEditorDialog';
import { GamepadManager, GamepadState, MoonlightControllerType, MouseEmulationCallback } from '../service/input/GamepadManager';
import {
  GyroAssistService,
  GYRO_TARGET_PREF_KEY,
  GYRO_TARGET_RIGHT_STICK
} from '../service/input/GyroAssistService';
import {
  MoonBridge,
  BUTTON_ACTION_PRESS,
  BUTTON_ACTION_RELEASE
} from '../service/streaming/MoonBridge';
import { SuperCmd, NvHttp } from '../service/streaming/NvHttp';
import { VirtualKey, KeyAction, CustomKeyDef, createDefaultKeyDef, KeyboardAction, MouseButtonAction, sendShortcutKeys } from '../service/customkey/CustomKeyTypes';
import { pointer } from '@kit.InputKit';
import { InputInterceptorService } from '../service/input/InputInterceptorService';
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { SettingsKeys } from '../service/SettingsService';
import { AihdrModifier, isAihdrSupported } from '../components/AihdrModifier';
import { StreamInputHandler, StreamHotkeyAction } from '../service/streaming/StreamInputHandler';
import { StreamingSession } from '../service/streaming/StreamingSession';
import { StreamLifecycleManager } from '../service/streaming/StreamLifecycleManager';
import { StreamIMEManager } from '../service/streaming/StreamIMEManager';
import { VirtualKeyboard } from '../components/virtual/VirtualKeyboard';
import { CustomKeyOverlay } from '../components/CustomKeyOverlay';
import {
  RightQuickDock,
  RightQuickDockEditorDialog,
  RightDockItem,
  defaultRightDockItems,
  loadRightDockItems,
  saveRightDockItems,
  rightDockKeysFromChord
} from '../components/RightQuickDock';
import {
  VirtualWasdOverlay,
  VirtualWasdConfig,
  defaultVirtualWasdConfig,
  loadVirtualWasdConfig,
  saveVirtualWasdConfig
} from '../components/VirtualWasdOverlay';
import {
  RightCameraLookZone,
  CameraLookZoneConfig,
  CAMERA_LOOK_ZONE_VISIBLE_PREF_KEY,
  defaultCameraLookZoneConfig,
  loadCameraLookZoneConfig,
  saveCameraLookZoneConfig,
  cameraLookModeLabel
} from '../components/RightCameraLookZone';
import {
  VirtualControlPresetStore,
  parseKeysPresetData
} from '../service/VirtualControlPresetStore';
import { StreamSessionReport, StreamReportData, StreamReportStats, StreamReportConfigSnapshot, createEmptyStreamReport, createStreamReportConfigSnapshot, buildStreamReportDataFromSnapshot, buildStreamDiagnosticsText, markStreamReportAiLoading } from '../components/StreamSessionReport';
import { CustomKeyManager, CustomKeyManagerHost, SessionLike } from '../service/customkey/CustomKeyManager';
import { CustomKeyStore } from '../service/customkey/CustomKeyStore';
import { PanZoomHandler, PanZoomState, PointXY } from '../service/input/PanZoomHandler';
import { AiKeyService, AiKeyRecommendation } from '../service/AiKeyService';
import { StreamReportAiService } from '../service/StreamReportAiService';
import { ComputerManager } from '../service/ComputerManager';
import { ToastQueue } from '../utils/ToastQueue';
import { NetworkBoostService, SystemNetScene, SystemNetSceneListener } from '../service/network/NetworkBoostService';
import { ClipboardSyncObserver, ClipboardSyncService } from '../service/clipboard/ClipboardSyncService';
import { ClipboardSyncConfig, ClipboardWireFrame } from '../service/clipboard/ClipboardSyncConfig';
import { sendClipboardData } from '../service/jni/ClipboardBridge';
import { SunshineClipboardBlobTransport } from '../service/clipboard/SunshineClipboardBlobTransport';
import { ThreeFingerImeGestureHandler, ThreeFingerImeGestureResult } from '../service/input/ThreeFingerImeGestureHandler';
import {
  HostCompanionService,
  CompanionDisplayInfo,
  SessionOutputInfo,
  DEFAULT_COMPANION_PORT,
  SelectDisplayPayload,
  DisplaySessionPayload
} from '../service/HostCompanionService';
import { AutoUnlockService } from '../service/AutoUnlockService';
import { selectBestAddress } from '../model/ComputerInfo';
import { parseAddressAndPort } from '../utils/NetHelper';
import { StringUtil } from '../utils/StringUtil';
import { Logger } from '../common/Logger';
import { UI } from '../common/UI';

/** 串流 NavDestination 的焦点 key，供 requestStreamFocus 拉回键盘焦点 */
const STREAM_FOCUS_KEY = 'streamNavDestination';

/** 底部独立快捷键栏持久化键 */
const BOTTOM_SHORTCUT_BAR_PREF_KEY = 'piulink.bottomShortcutBar.visible';
const CURSOR_SCALE_PREF_KEY = 'cursor_scale_percent';
const BOTTOM_SHORTCUT_BAR_OFFSET_Y_PREF_KEY = 'piulink.bottomShortcutBar.offsetY';

function isSensitiveClipboardText(text: string): boolean {
  if (/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----/.test(text)) {
    return true;
  }
  if (/^(ghp_|gho_|github_pat_|sk-[A-Za-z0-9]{16,}|AKIA[0-9A-Z]{16})/.test(text)) {
    return true;
  }
  if (/^eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}$/.test(text)) {
    return true;
  }
  return false;
}
const BOTTOM_SHORTCUT_BAR_CUSTOM_PREF_KEY = 'piulink.bottomShortcutBar.customShortcuts';
const FLOATING_HANDLE_AUTO_DIM_PREF_KEY = 'piulink.floatingHandle.autoDim';
const FLOATING_HANDLE_HIDE_LEFT_PREF_KEY = 'piulink.floatingHandle.hideLeft';
const FLOATING_HANDLE_HIDE_RIGHT_PREF_KEY = 'piulink.floatingHandle.hideRight';
const FLOATING_HANDLE_LEFT_OFFSET_Y_PREF_KEY = 'piulink.floatingHandle.leftOffsetY';
const STREAM_ORIENTATION_MODE_PREF_KEY = 'piulink.stream.orientationMode';
const GAMEPAD_LAYOUT_PREF_KEY = 'piulink.virtualGamepad.layout';
const FLOATING_HANDLE_IDLE_MS = 4000;

interface VirtualGamepadLayoutConfig {
  offsetX: number;
  offsetY: number;
}

interface BottomShortcutPreset {
  label: string;
  keys: number[];
}

const BOTTOM_SHORTCUT_PRESETS: BottomShortcutPreset[] = [
  { label: 'Ctrl+C', keys: [VirtualKey.VK_CONTROL, 0x43] },
  { label: 'Ctrl+V', keys: [VirtualKey.VK_CONTROL, 0x56] },
  { label: 'Alt+Tab', keys: [VirtualKey.VK_MENU, VirtualKey.VK_TAB] },
  { label: 'Win+D', keys: [VirtualKey.VK_LWIN, VirtualKey.VK_D] },
  { label: 'Esc', keys: [VirtualKey.VK_ESCAPE] },
  { label: 'Ctrl+Z', keys: [VirtualKey.VK_CONTROL, 0x5A] },
  { label: 'Ctrl+S', keys: [VirtualKey.VK_CONTROL, 0x53] }
];

/** MouseEmulationCallback 的具体实现，桥接 MoonBridge 鼠标 API */
class MoonBridgeMouseCallback implements MouseEmulationCallback {
  sendMouseMove(deltaX: number, deltaY: number): void {
    MoonBridge.sendMouseMove(deltaX, deltaY);
  }
  sendMouseButtonDown(button: number): void {
    MoonBridge.sendMouseButton(BUTTON_ACTION_PRESS, button);
  }
  sendMouseButtonUp(button: number): void {
    MoonBridge.sendMouseButton(BUTTON_ACTION_RELEASE, button);
  }
  sendMouseHighResScroll(scrollAmount: number): void {
    MoonBridge.sendMouseHighResScroll(scrollAmount);
  }
  sendMouseHighResHScroll(scrollAmount: number): void {
    MoonBridge.sendMouseHighResHScroll(scrollAmount);
  }
}

class StreamClipboardObserver implements ClipboardSyncObserver {
  onError(error: string): void {
    ToastQueue.show({ message: `剪贴板同步错误: ${error}`, duration: 2000 });
  }
}


interface Ds5TouchIndicator {
  pointerId: number;
  x: number;
  y: number;
  contactActive: boolean;
  clickPressed: boolean;
  opacity: number;
  scale: number;
}

interface CompanionTarget {
  host: string;
  httpsPort: number;
  companionPort: number;
  serverCert: string;
  uuid: string;
}

class BuiltStreamReport {
  data: StreamReportData = createEmptyStreamReport();
  stats: StreamReportStats = new StreamReportStats();
  config: StreamReportConfigSnapshot | null = null;
  durationMs: number = 0;
  diagnosticsText: string = '';
}

/** StreamPage 对 CustomKeyManager 的宿主回调实现 */
class CustomKeyManagerHostImpl implements CustomKeyManagerHost {
  getSessionFn: () => SessionLike | null = () => null;
  toggleVirtualKeyboardFn: () => void = () => {};
  showIMEFn: () => void = () => {};
  openGameMenuFn: () => void = () => {};
  toggleMouseModeFn: () => void = () => {};
  switchProfileFn: () => void = () => {};
  toggleEditModeFn: () => void = () => {};
  hideCustomKeysFn: () => void = () => {};
  onCustomKeysImportedFn: () => void = () => {};

  getSession(): SessionLike | null {
    return this.getSessionFn();
  }

  toggleVirtualKeyboard(): void {
    this.toggleVirtualKeyboardFn();
  }

  showIME(): void {
    this.showIMEFn();
  }

  openGameMenu(): void {
    this.openGameMenuFn();
  }

  toggleMouseMode(): void {
    this.toggleMouseModeFn();
  }

  switchProfile(): void {
    this.switchProfileFn();
  }

  toggleEditMode(): void {
    this.toggleEditModeFn();
  }

  hideCustomKeys(): void {
    this.hideCustomKeysFn();
  }

  onCustomKeysImported(): void {
    this.onCustomKeysImportedFn();
  }
}

@Component
struct StreamPage {
  // ViewModel
  @State viewModel: StreamViewModel = new StreamViewModel();
  
  // 网络质量警告（通过 AppStorage 跨 NAPI 边界可靠同步）
  @StorageLink('connectionPoor') connectionPoor: boolean = false;

  // 连接中遮罩使用的应用海报（由 AppListPageV2 传入），让等待 launchApp/首帧时不再是纯黑屏
  @State posterPath: string = '';
  // 全局底商：PcView 加载的背景壁纸。posterPath 为空时（从 PcCard 直接串流）底到这里
  @StorageLink('globalBackgroundImageUrl') globalBgUrl: string = '';
  // 连接中遮罩随机展示的小课堂提示
  @State connectingTip: string = '';
  
  // UI 状态
  @State xComponentWidth: Length = '100%';
  @State xComponentHeight: Length = '100%';
  @State xComponentAlignment: Alignment = Alignment.Center;  // 画面位置（9 宫格）
  @State xComponentOffsetX: number = 0;  // 画面水平偏移 (vp)
  @State xComponentOffsetY: number = 0;  // 画面垂直偏移 (vp)
  @State showKeyboardPanel: boolean = false;  // 系统键盘输入面板
  @State showEntryGuide: boolean = false;     // 首次串流轻量引导胶囊
  private entryGuideTimer: number = -1;
  private textFocusProbeTimer: number = -1;
  private textFocusProbing: boolean = false;
  /** IME bar 锁定状态：锁定后点击串流画面不会收起 IME / IME bar */
  @State imePanelLocked: boolean = false;
  @State keyboardHeight: number = 0;  // IME 键盘高度 (vp)
  @State showVirtualKeyboard: boolean = false;  // PC 虚拟键盘
  @State rightDockItems: RightDockItem[] = defaultRightDockItems();
  @State private rightDockEditorOpen: boolean = false;
  private rightDockEditorController: CustomDialogController | null = null;
  @State gameLookMode: boolean = false;  // 3D 游戏视角模式（滑动发送相对鼠标增量）
  private gameLookPointerId: number = -1;
  private gameLookLastX: number = 0;
  private gameLookLastY: number = 0;
  private gameLookAccumX: number = 0;
  private gameLookAccumY: number = 0;
  private readonly gameLookSensitivity: number = 1.6;
  private savedLocalCursorBeforeGameLook: boolean = false;
  @State showVirtualWasd: boolean = false;  // 王者荣耀风格虚拟 WASD 摇杆
  @State wasdEditMode: boolean = false;  // 虚拟 WASD 摇杆编辑模式
  @State wasdConfig: VirtualWasdConfig = defaultVirtualWasdConfig();
  @State showCameraLookZone: boolean = false;  // UU 风格右半屏 3D 视角滑动区
  @State cameraLookZoneEditMode: boolean = false;  // 3D 视角滑动区编辑模式
  @State cameraLookZoneConfig: CameraLookZoneConfig = defaultCameraLookZoneConfig();
  @State showBottomShortcutBar: boolean = false;  // 底部独立快捷键栏（0 遮挡远程画面）
  @State bottomBarCollapsed: boolean = false;  // 底部快捷键栏折叠为胶囊
  @State bottomBarOffsetY: number = 0;  // 底部快捷键栏垂直拖拽偏移 (vp, 向上为正)
  private bottomBarDragStartOffsetY: number = 0;
  @State stickyCtrl: boolean = false;
  @State stickyAlt: boolean = false;
  @State stickyShift: boolean = false;
  @State stickyWin: boolean = false;
  @State customBottomShortcuts: CustomBottomShortcut[] = [];
  private bottomBarShortcutDialogController: CustomDialogController | null = null;
  private inStreamTransferController: CustomDialogController | null = null;
  // 悬浮按钮闲置半透明与隐藏开关
  @State floatingHandleAutoDim: boolean = true;
  @State floatingHandlesDimmed: boolean = false;
  private floatingHandleIdleTimer: number = -1;
  @State hideLeftFloatingBall: boolean = false;
  @State hideRightQuickDock: boolean = false;
  @State leftFloatingBallOffsetY: number = 0;
  private leftBallDragStartOffsetY: number = 0;
  @State screenOrientationMode: 'auto' | 'landscape' | 'portrait' = 'auto';
  // 虚拟手柄位置与安全区适配
  @StorageProp('bottomSafeHeight') bottomSafeHeight: number = 0;
  @State gamepadOffsetX: number = 0;
  @State gamepadOffsetY: number = 0;
  @State gamepadEditMode: boolean = false;
  private gamepadDragStartX: number = 0;
  private gamepadDragStartY: number = 0;
  private gamepadOriginOffsetX: number = 0;
  private gamepadOriginOffsetY: number = 0;
  @State streamContainerWidthVp: number = 0;
  @State streamContainerHeightVp: number = 0;
  @State showCustomKeys: boolean = false;  // 自定义按键覆盖层
  @State customKeyEditMode: boolean = false;  // 自定义按键编辑模式
  @State customKeyProfileVersion: number = 0;  // 配置切换信号（递增触发 Overlay 重载）
  /**
   * 自定义按键命中测试刷新触发器。
   * ArkUI 首次渲染时 .position() 子组件的命中测试区域可能未正确建立，
   * 通过在父层触发一次重渲染来刷新命中测试树（参见 ARKUI_TOUCH_HANDLING_LESSONS.md）。
   */
  @State private customKeyHitReady: number = 0;
  /** 串流结束后的可分享战报 */
  @State private showStreamReport: boolean = false;
  @State private streamReportData: StreamReportData = createEmptyStreamReport();
  @State private streamDiagnosticsText: string = '';
  /** 用户设置：优先使用虚拟键盘 */
  private useVirtualKeyboard: boolean = false;
  /** 待对话框关闭后显示 IME */
  private pendingShowIME: boolean = false;
  /** 虚拟手柄+触摸共存 */
  @State touchPassthrough: boolean = false;
  /** 虚拟手柄缩放比例 */
  @State controllerScaleValue: number = 1.0;
  @State controllerMirrorX: boolean = false;
  /** 虚拟手柄透明度 */
  @State controllerOpacityValue: number = 0.75;
  /** 双指缩放模式开关（启用后触摸用于缩放/平移，不发送给远端） */
  @State isTouchOverrideEnabled: boolean = false;
  /** 视频缩放倍数 */
  @State videoScale: number = 1.0;
  /** 视频水平平移 (vp) */
  @State videoTranslateX: number = 0;
  /** 视频垂直平移 (vp) */
  @State videoTranslateY: number = 0;
  /** 区域 DS5 触控板本地触点回显，短暂显示且不参与命中测试。 */
  @State private ds5TouchIndicators: Ds5TouchIndicator[] = [];
  /** DS5 区域在视频归一化坐标中的持久化矩形。 */
  @State private ds5TouchpadZoneRect: string = TouchpadZoneGeometry.DEFAULT_ZONE_RECT;
  /** 边缘调整期间强调边框，松手后回到普通轮廓。 */
  @State private ds5TouchpadZoneResizing: boolean = false;
  /** 对齐 Android：启用/串流开始后短暂显示区域轮廓。 */
  @State private ds5TouchpadZoneRevealVisible: boolean = false;
  /** 屏幕有触摸时保持区域轮廓可见，抬起后短暂淡出。 */
  @State private ds5TouchpadZoneTouchVisible: boolean = false;
  private ds5TouchpadZoneRevealTimer: number = -1;
  private ds5TouchpadZoneTouchFadeTimer: number = -1;
  private ds5TouchActiveIds: Set<number> = new Set<number>();

  // 鼠标高帧率保持（C++ Monitor 不可用时的 fallback）
  // 使用 DisplaySync 直接向系统合成器请求高刷新率，
  // 解决无触摸时 ArkUI .onMouse 降至 ~30Hz 的问题
  private mouseDisplaySync: displaySync.DisplaySync | null = null;
  private streamDisplaySync: displaySync.DisplaySync | null = null;
  private streamFrameDiagnosticTimer: number | null = null;
  private streamDisplayCallbacks: number = 0;
  private xComponentFrameRequestActive: boolean = false;
  /** 游戏菜单的鼠标挂起所有权（帮助浮层侧由 hotkeyHelpVisible 表达，两者取或） */
  @State private menuMouseSuspended: boolean = false;
  @State private hotkeyHelpVisible: boolean = false; // 快捷键帮助浮层（交互弹层，参与复焦守卫+鼠标挂起）
  /** 帮助浮层跨重连留存且关闭时新会话尚未就绪（CONNECTING）：CONNECTED 后补做恢复 */
  private pendingHotkeyDialogRecovery: boolean = false;
  /** 帮助浮层显示期间被跳过的拦截器启动：浮层关闭后按当前设置补启动 */
  private pendingHotkeyInterceptorStart: boolean = false;
  /** 退出串流流程开始（stopStreaming / quitGameAndReturn）：浮层关闭不再恢复输入 */
  private streamExiting: boolean = false;
  @State private streamWindowFocused: boolean = true;
  
  // ── 解耦的处理器/管理器 ──
  private inputHandler: StreamInputHandler = new StreamInputHandler();
  private lifecycleManager: StreamLifecycleManager = new StreamLifecycleManager();
  // 字段初始化阶段组件未挂载，this.getUIContext() 不可用，走全局 UI 载体取 context
  private imeManager: StreamIMEManager = new StreamIMEManager(UI.get().getHostContext() as common.UIAbilityContext);
  private clipboardSyncService: ClipboardSyncService | null = null;
  
  // 对话框控制器
  private gameMenuDialogController: CustomDialogController | null = null;
  private shortcutEditorController: CustomDialogController | null = null;
  private optionPickerDialogController: CustomDialogController | null = null;
  private optionPickerDialogConfig: OptionPickerDialogConfig = {
    title: '',
    options: [],
    onSelect: () => {}
  };
  
  // XComponent 实际渲染尺寸缓存（由 onAreaChange 回调更新）
  // 窗口模式下 xComponentWidth/Height='100%'，实际 vp 尺寸需从 onAreaChange 获取
  private xComponentActualWidthVp: number = 0;
  private xComponentActualHeightVp: number = 0;
  private videoViewportWidthVp: number = 0;
  private videoViewportHeightVp: number = 0;
  /** 用于把虚拟手柄覆盖层触点换算回视频坐标。 */
  private xComponentGlobalLeftVp: number = 0;
  private xComponentGlobalTopVp: number = 0;
  private containerGlobalLeftVp: number = 0;
  private containerGlobalTopVp: number = 0;

  // 组件控制器和服务
  private xComponentController: XComponentController = new XComponentController();
  @State aihdrModifier: AihdrModifier = new AihdrModifier();
  private context: common.UIAbilityContext = UI.get().getHostContext() as common.UIAbilityContext;
  private touchInputHandler: TouchInputHandler = new TouchInputHandler();
  private windowManager: StreamWindowManager | null = null;
  private menuManager: StreamMenuManager | null = null;
  private shortcutManager: ShortcutManager = ShortcutManager.getInstance();
  private gamepadManager: GamepadManager = GamepadManager.getInstance();
  private customKeyManager: CustomKeyManager | null = null;
  private panZoomHandler: PanZoomHandler = new PanZoomHandler();
  private threeFingerImeGestureHandler: ThreeFingerImeGestureHandler = new ThreeFingerImeGestureHandler();
  private controllerTypes: Map<number, number> = new Map();  // slot → MoonlightControllerType
  private aiKeyService: AiKeyService | null = null;
  private aiKeyNvHttp: NvHttp | null = null;
  private streamReportAiService: StreamReportAiService | null = null;
  private streamReportAiRequestId: number = 0;
  // AI 可用性探测的延时定时器，aboutToDisappear 时需清理
  private aiProbeTimer: number | null = null;
  // 页面已销毁标志：startStreaming 异步链路在销毁后恢复时据此放弃启动，
  // 防止已销毁页面重新产生高刷请求
  private pageDisposed: boolean = false;
  private streamStarting: boolean = false;
  private xComponentSurfaceAlive: boolean = false;
  private clipboardStartGeneration: number = 0;
  private ds5TouchFadeTimers: Map<number, number> = new Map();
  private managedTimers: Set<number> = new Set();

  private scheduleManagedTimeout(fn: () => void, delayMs: number): number {
    const id = setTimeout(() => {
      this.managedTimers.delete(id);
      if (this.pageDisposed) return;
      fn();
    }, delayMs);
    this.managedTimers.add(id);
    return id;
  }

  private clearAllManagedTimers(): void {
    this.managedTimers.forEach((id: number) => {
      clearTimeout(id);
    });
    this.managedTimers.clear();
  }
  
  // 页面参数
  private computerId: string = '';
  private appId: number = 0;
  private appName: string = '';
  private displayGuid: string = '';
  private useVdd: boolean = false;
  private cmdList: SuperCmd[] = [];  // 超级指令列表
  private enableBackgroundTask: boolean = true;  // 后台保活开关
  private disableWarnings: boolean = false;      // 禁用网络警告提示
  private autoPipEnabled: boolean = false;       // 切后台自动画中画
  private touchpadSensitivity: number = 1.5;     // 触控板灵敏度
  @State private cursorScalePercent: number = 100; // 鼠标指针大小 (1%–200%)
  private hostScreenOff: boolean = false;        // 被控端息屏状态
  private hostScreenOffPollGen: number = 0;      // 防止并发切换竞态
  private lockOnDisconnect: boolean = false;     // 断开后锁定主机状态
  private lockOnDisconnectPollGen: number = 0;   // 防止并发切换竞态
  private superScreenActive: boolean = false;    // 超级屏状态
  private cachedDisplays: StreamDisplayItem[] = [];
  private displayRefreshSeq: number = 0;
  private companionPort: number = DEFAULT_COMPANION_PORT;
  private preparedRequestId: string = '';
  private hasAutoUnlockCredential: boolean = false;
  private autoUnlockAttemptedThisSession: boolean = false;
  private remoteClipboardSequence: number | null = null;
  private endStreamReportEnabled: boolean = false;  // 结束串流显示数据/战报开关
  private streamStartedAtMs: number = 0;  // 本次串流真正连上后的时间戳
  private pendingStreamShutdown: Promise<void> | null = null;
  private pendingStreamShutdownLabel: string = '';
  private isClosingStreamReport: boolean = false;

  // ── Network Boost 场景监听（弱信号/拥塞 提示） ──
  private netSceneListener: SystemNetSceneListener | null = null;
  private netSceneToastedAt: number = 0;
  private netSceneLastKey: string = '';
  
  aboutToAppear(): void {
    let params: StreamPageParams | undefined = undefined;
    try {
      params = AppNav.topParams<StreamPageParams>();
    } catch (err) {
      Logger.warn('StreamPage', `[StreamPage] 读取页面参数失败: ${err}`);
    }
    if (params) {
      this.computerId = params.computerId;
      this.appId = params.appId;
      this.appName = params.appName || '';
      this.displayGuid = params.displayGuid || '';
      this.useVdd = params.useVdd || false;
      // 连接中遮罩背景（应用海报），让等待首帧时有视觉锚点
      this.posterPath = params.posterPath || '';
      // 解析超级指令列表
      if (params.cmdList) {
        try {
          this.cmdList = JSON.parse(params.cmdList) as SuperCmd[];
        } catch {
          this.cmdList = [];
        }
      }
    }
    // 每次进入随机选一条小课堂提示
    this.connectingTip = pickRandomConnectingTip();
    // 主机息屏状态仅绑定当前主机与当前会话实测确认结果，不跨主机复用全局持久化键值
    this.hostScreenOff = false;
    PreferencesUtil.get<boolean>(this.hostPrefKey('lockOnDisconnect'), false).then((enabled: boolean) => {
      if (!this.pageDisposed) {
        this.lockOnDisconnect = enabled;
      }
    }).catch(() => {});

    // 自动加载游戏关联的自定义按键配置（按 hostUuid + appId 隔离，避免跨主机同名 appId 互相覆盖）
    if (this.appId > 0) {
      const hostProfileKey = this.hostPrefKey(`customKeyProfile.${this.appId}`);
      PreferencesUtil.get<string>(hostProfileKey, '').then(async (savedName: string) => {
        if (this.pageDisposed) return;
        if (savedName) {
          const switched = await CustomKeyStore.switchProfile(savedName);
          if (switched) {
            this.customKeyProfileVersion++;
            Logger.info('StreamPage', `[StreamPage] 自动加载主机专属游戏配置: ${switched.name}`);
            return;
          }
        }
        const profile = await CustomKeyStore.loadGameProfile(this.appId);
        if (profile && !this.pageDisposed) {
          this.customKeyProfileVersion++;
          Logger.info('StreamPage', `[StreamPage] 自动加载游戏配置: ${profile.name}`);
        }
      }).catch(() => {});
    }
    
    // 初始化 AI 按键推荐服务
    // 注意：AI 探测的 HTTPS 请求会与串流启动链路抢带宽 / TLS handshake，因此这里只创建
    // 服务实例，把可用性探测推迟到 startStreaming() 成功之后再触发（见 probeAiAvailable）。
    if (this.computerId) {
      try {
        const computer = ComputerManager.getInstance().getComputer(this.computerId);
        if (computer) {
          if (computer.companionPort && computer.companionPort > 0) {
            this.companionPort = computer.companionPort;
          }
          const nvHttp = NvHttp.fromComputer(computer, this.context);
          this.aiKeyService = new AiKeyService(nvHttp, this.context);
          this.streamReportAiService = new StreamReportAiService(nvHttp);
          this.aiKeyNvHttp = nvHttp;
          AutoUnlockService.hasCredential(this.context, computer.uuid).then((hasCred: boolean) => {
            this.hasAutoUnlockCredential = hasCred;
          }).catch(() => {});
        }
      } catch (err) {
        Logger.warn('StreamPage', `[StreamPage] AI 服务初始化失败: ${err}`);
      }
    }

    // 初始化窗口管理器
    this.windowManager = new StreamWindowManager(this.context);
    this.windowManager.setOnWindowSizeChanged(() => this.recalculateXComponentSize());
    this.windowManager.setOnWindowFocusChanged((focused: boolean) => {
      this.streamWindowFocused = focused;
      if (!this.viewModel.isConnected) return;
      if (!focused) {
        // 失焦（Alt+Tab 切走 / 弹系统对话框）：释放所有按键，
        // 防止 KEY_UP 丢失导致主机端修饰键/普通键卡住
        this.inputHandler.releaseAllKeys();
        this.touchInputHandler.cancelActiveInput();
        this.resetGameLookTouch();
        this.inputHandler.stopMouseInterceptor();
        this.stopMouseKeepAlive();
      } else {
        // 焦点恢复：对账仍被物理按住的按键（补发差量事件），再恢复鼠标；
        // 焦点可能已被系统弹窗/切走时重置，重新拉回本页以保证键盘可达
        this.requestStreamFocus();
        this.inputHandler.reconcileKeyState();
        if (!this.menuMouseSuspended && !this.hotkeyHelpVisible) {
          this.resumeMouseInterceptor();
        }
      }
    });

    // 注册 Network Boost 网络场景监听（弱信号/拥塞 提示）
    this.netSceneListener = (scene: SystemNetScene): void => {
      this.handleNetworkScene(scene);
    };
    try {
      NetworkBoostService.getInstance().addSceneListener(this.netSceneListener);
    } catch (err) {
      Logger.warn('StreamPage', `[StreamPage] NetworkBoost 监听不可用: ${err}`);
      this.netSceneListener = null;
    }
    
    // 初始化快捷键管理器
    this.shortcutManager.initialize(this.context);
    
    // 初始化菜单管理器
    this.menuManager = new StreamMenuManager(this.viewModel, {
      onResume: () => {
        // 继续游戏 - 不做任何事情
      },
      onDisconnect: () => {
        this.stopStreaming();
      },
      onQuitGame: () => {
        this.quitGameAndReturn();
      },
      onTouchModeChanged: (mode: string) => {
        this.setTouchMode(mode);
      },
      onShowTouchModeMenu: () => {
        this.scheduleManagedTimeout(() => {
          this.showTouchModeMenu();
        }, 100);
      }
    });
    
    // 初始化手柄管理器
    this.initializeGamepad();

    // 初始化自定义按键管理器
    const customKeyHost = new CustomKeyManagerHostImpl();
    customKeyHost.getSessionFn = (): SessionLike | null => this.viewModel.getSession();
    customKeyHost.toggleVirtualKeyboardFn = (): void => {
      if (this.useVirtualKeyboard) {
        this.showVirtualKeyboard = !this.showVirtualKeyboard;
      } else {
        this.imeManager.show();
      }
    };
    customKeyHost.showIMEFn = (): void => { this.imeManager.show(); };
    customKeyHost.openGameMenuFn = (): void => { this.showStreamMenu(); };
    customKeyHost.toggleMouseModeFn = (): void => {
      // 切换鼠标模式（复用菜单管理器提供的触摸模式切换）
      this.showTouchModeMenu();
    };
    customKeyHost.switchProfileFn = (): void => {
      this.cycleCustomKeyProfile();
    };
    customKeyHost.toggleEditModeFn = (): void => {
      this.customKeyEditMode = !this.customKeyEditMode;
    };
    customKeyHost.hideCustomKeysFn = (): void => {
      this.setCustomKeysVisible(false);
    };
    customKeyHost.onCustomKeysImportedFn = (): void => { this.setCustomKeysVisible(true); };
    this.customKeyManager = new CustomKeyManager(customKeyHost);
    
    // 初始化输入处理器
    this.inputHandler.initialize(this.viewModel, this.gamepadManager);
    this.touchInputHandler.setDs5TouchpadZonePreviewCallback((zone: TouchpadZoneRect): void => {
      this.ds5TouchpadZoneRect = TouchpadZoneGeometry.formatZoneRect(zone);
    });
    this.touchInputHandler.setDs5TouchpadZoneChangedCallback((zone: TouchpadZoneRect): void => {
      this.persistDs5TouchpadZone(zone);
    });
    this.touchInputHandler.setDs5TouchpadZoneResizingCallback((resizing: boolean): void => {
      this.ds5TouchpadZoneResizing = resizing;
    });
    this.inputHandler.setOnShowStreamMenu(() => this.showStreamMenu());
    // 三修饰键本地热键（Ctrl+Alt+Shift+{Q,S,X}，对齐 Android 原版）
    this.inputHandler.setOnHotkeyAction((action: StreamHotkeyAction): void => {
      this.handleStreamHotkey(action);
    });
    // 帮助浮层跨重连留存且关闭时新会话未就绪：CONNECTED 翻转（首帧上屏）后补做恢复 + 锁屏自动解锁
    this.viewModel.onConnected = (): void => {
      if (!this.pageDisposed && !this.streamExiting && !this.viewModel.isStopping) {
        this.lifecycleManager.markStreamConnected();
      }
      if (this.hostScreenOff && !this.pageDisposed && !this.streamExiting) {
        try {
          MoonBridge.sendPiuLinkControl(6, 1);
        } catch {
          // ignore if host or protocol does not support host-screen-off
        }
      }
      if (this.lockOnDisconnect && !this.pageDisposed && !this.streamExiting) {
        try {
          MoonBridge.sendPiuLinkControl(7, 1);
        } catch {
          // ignore if host or protocol does not support lock-on-disconnect
        }
      }
      if (this.isDs5TouchMode(this.viewModel.touchMode)) {
        this.showDs5TouchpadZoneReveal();
      }
      if (!this.autoUnlockAttemptedThisSession && !this.pageDisposed && !this.streamExiting) {
        this.autoUnlockAttemptedThisSession = true;
        this.triggerAutoUnlock(true).catch(() => {});
      }
      if (!this.pendingHotkeyDialogRecovery) return;
      this.pendingHotkeyDialogRecovery = false;
      if (this.pageDisposed || this.viewModel.isStopping || this.streamExiting) return;
      this.finishHotkeyDialogRecovery(false);
    };

    // 初始化双指缩放处理器
    this.panZoomHandler.setOnStateChanged((state: PanZoomState) => {
      this.videoScale = state.scale;
      this.videoTranslateX = state.translateX;
      this.videoTranslateY = state.translateY;
      // ArkUI Stack 上的 .scale/.translate 已在 hit-test 阶段将 XComponent.onTouch 坐标转换到局部坐标系，
      // 不再叠加 panZoomHandler.inverseTransform，避免缩放状态下双重逆变换导致触控偏移。
      this.touchInputHandler.setCoordinateTransform(null);
    });
    
    // 初始化生命周期管理器
    this.lifecycleManager.initialize(this.viewModel, this.windowManager, {
      updateXComponentSize: (width: Length, height: Length) => {
        this.xComponentWidth = width;
        this.xComponentHeight = height;
      },
      updatePanZoomParentSize: (width: number, height: number) => {
        this.panZoomHandler.setParentSize(width, height);
      },
      stopStreaming: () => {
        this.stopStreaming();
      },
      reconnectStreaming: () => {
        this.reconnectStreaming();
      },
      releaseAllKeys: () => {
        this.inputHandler.releaseAllKeys();
      },
      reconcileKeyState: () => {
        this.inputHandler.reconcileKeyState();
      },
      stopKeyboardForwarding: () => {
        this.inputHandler.stopKeyInterceptor();
        this.inputHandler.stopModifierWatchdog();
      },
      setNativeVSyncForeground: (foreground: boolean) => {
        try { MoonBridge.setNativeVSyncForeground(foreground); } catch (e) {
          Logger.warn('StreamPage', `NativeVSync visibility update failed: ${e}`);
        }
        if (!foreground) {
          this.stopDetailedHudLogging();
        } else if (!this.pageDisposed && !this.streamExiting && this.viewModel.isConnected &&
          AppStorage.get<string>('piulink_hud_mode') === 'detailed') {
          this.startDetailedHudLogging();
        }
      }
    });
    
    // 初始化 IME 管理器
    this.imeManager.initialize(this.viewModel, {
      onKeyboardVisibilityChanged: (visible: boolean) => {
        this.showKeyboardPanel = visible;
        this.updateKeyboardViewportOffset();
        // IME 真正关闭时同步释放锁定状态
        if (!visible) {
          this.imePanelLocked = false;
          // IME 收起会让焦点悬空，延迟等其 teardown 完成后拉回本页
          this.scheduleManagedTimeout(() => this.requestStreamFocus(), 120);
        }
      },
      onKeyboardHeightChanged: (height: number) => {
        this.keyboardHeight = height;
        this.updateKeyboardViewportOffset();
      }
    });
    
    // 获取屏幕尺寸
    this.initializeDisplay();
    
    // 注册应用状态监听
    this.lifecycleManager.registerAppStateListener();
    
    // 注册屏幕方向变化监听
    this.lifecycleManager.registerDisplayChangeListener();
  }
    /**
   * 初始化手柄输入
   */
  private initializeGamepad(): void {
    this.gamepadManager.setListener({
      onGamepadConnected: (deviceId: number, name: string, controllerType: number) => {
        Logger.info('StreamPage', `手柄已连接: ${name} (ID: ${deviceId}, Type: ${controllerType})`);
        this.controllerTypes.set(deviceId, controllerType);
        ToastQueue.show({ message: `手柄已连接: ${name}` });
      },
      onGamepadDisconnected: (deviceId: number) => {
        Logger.info('StreamPage', `手柄已断开: ID ${deviceId}`);
        this.controllerTypes.delete(deviceId);
        ToastQueue.show({ message: '手柄已断开' });
      },
      onGamepadInput: (deviceId: number, state: GamepadState) => {
        this.handleGamepadInput(deviceId, state);
      },
      onGamepadCapabilitiesChanged: (slotId: number, controllerType: number) => {
        this.controllerTypes.set(slotId, controllerType);
        this.viewModel.refreshGamepadCapabilities(slotId, controllerType);
      }
    });

    // 设置鼠标模拟回调 — 手柄摇杆→鼠标移动/按键→鼠标按键
    this.gamepadManager.setMouseEmulationCallback(new MoonBridgeMouseCallback());

    // 设置触摸板鼠标回调 — DualSense/DS4 触摸板→鼠标移动
    this.gamepadManager.setTouchpadMouseCallback((deltaX: number, deltaY: number) => {
      MoonBridge.sendMouseMove(deltaX, deltaY);
    });

    // 设置长按 Start 显示菜单的回调
    this.gamepadManager.setShowGameMenuCallback(() => {
      this.showStreamMenu();
    });
  }
  
  // 未识别 USB 手柄检测：本次串流是否已弹过提示
  private unhandledUsbHintShownThisSession: boolean = false;
  // 已调度的检测定时器
  private unhandledUsbDetectTimer: number | null = null;
  // 重新检测周期（首次延迟，覆盖热插拔的简单场景）
  private static readonly UNHANDLED_USB_DETECT_DELAY_MS: number = 5000;
  private static readonly UNHANDLED_USB_DETECT_REPEAT_MS: number = 10000;

  /**
   * 串流就绪后异步探测 AI LLM 可用性。
   * 推迟到此处而非 aboutToAppear，是为了避免与启动链路（serverinfo / launchApp / RTSP）
   * 抢带宽和 TLS 资源；用户也已经看到画面，多 1-3 秒延迟感知不到。
   */
  private probeAiAvailableDeferred(): void {
    const nvHttp = this.aiKeyNvHttp;
    if (!nvHttp) return;
    if (this.aiProbeTimer !== null) {
      clearTimeout(this.aiProbeTimer);
      this.aiProbeTimer = null;
    }
    this.aiProbeTimer = setTimeout(() => {
      this.aiProbeTimer = null;
      // 二次校验：页面已销毁则 aiKeyNvHttp 会被置空
      if (!this.aiKeyNvHttp) return;
      nvHttp.checkAiAvailable().then((available: boolean) => {
        if (available && this.aiKeyNvHttp) {
          ToastQueue.show({
            message: '✨ AI LLM 已连接，可使用 AIV+ 功能',
            duration: 2500
          });
        }
      }).catch((err: Error) => {
        Logger.warn('StreamPage', `[StreamPage] AI 可用性探测失败: ${err.message}`);
      });
    }, 2000);
  }

  /**
   * 调度未识别 USB 手柄检测：
   * - 串流连接成功后延时执行（让 GCK 充分扫描）
   * - 周期性重新检测（捕捉热插拔事件，无需挂订阅）
   * - 一旦弹过提示或用户选择不再提示，立即停止
   */
  private scheduleUnhandledUsbDetection(): void {
    if (this.unhandledUsbDetectTimer !== null) {
      return;
    }
    const tick = (): void => {
      this.unhandledUsbDetectTimer = null;
      // 串流已断开/页面销毁/已弹过 → 停止
      if (!this.viewModel.isConnected || this.unhandledUsbHintShownThisSession) {
        return;
      }
      this.runUnhandledUsbCheck().then(() => {
        if (!this.viewModel.isConnected || this.unhandledUsbHintShownThisSession) {
          return;
        }
        // 继续轮询（捕捉后续热插拔）
        this.unhandledUsbDetectTimer = setTimeout(
          tick,
          StreamPage.UNHANDLED_USB_DETECT_REPEAT_MS
        );
      });
    };
    this.unhandledUsbDetectTimer = setTimeout(tick, StreamPage.UNHANDLED_USB_DETECT_DELAY_MS);
  }

  private cancelUnhandledUsbDetection(): void {
    if (this.unhandledUsbDetectTimer !== null) {
      clearTimeout(this.unhandledUsbDetectTimer);
      this.unhandledUsbDetectTimer = null;
    }
  }

  /**
   * Network Boost 网络场景回调：弱信号预测/拥塞 提示用户
   * 同一类提示 30s 内不重复弹，避免轰炸。
   */
  private handleNetworkScene(scene: SystemNetScene): void {
    let key = '';
    let message = '';
    if (scene.weakSignalStartSec !== undefined && scene.weakSignalStartSec >= 0) {
      // 弱信号预测优先级最高
      key = 'weakSignal';
      const eta = Math.max(1, Math.round(scene.weakSignalStartSec));
      message = `📶 系统预测约 ${eta}s 后进入弱信号区，建议降低画质或保留信号良好位置`;
    } else if (scene.scene === 'congestion' &&
      (scene.recommendedAction === 'decreaseData' || scene.recommendedAction === 'suspendData')) {
      key = 'congestion';
      message = '📡 网络拥塞，可能出现卡顿，建议降低分辨率/码率';
    } else if (scene.scene === 'frequentHandover') {
      key = 'handover';
      message = '🔄 网络频繁切换中，可能影响串流稳定性';
    } else {
      // normal/keepData/increaseData 不打扰用户
      this.netSceneLastKey = '';
      return;
    }
    const now = Date.now();
    if (now - this.netSceneToastedAt < 15_000) {
      return;
    }
    if (key === this.netSceneLastKey && now - this.netSceneToastedAt < 30_000) {
      return;
    }
    this.netSceneLastKey = key;
    this.netSceneToastedAt = now;
    ToastQueue.show({ message, duration: 3000 });
  }

  private async runUnhandledUsbCheck(): Promise<void> {
    try {
      const list = this.gamepadManager.detectUnhandledUsbGamepadsThrottled();
      if (list.length === 0) {
        return;
      }
      const first = list[0];
      const extra = list.length > 1 ? `（共 ${list.length} 个）` : '';
      this.unhandledUsbHintShownThisSession = true;
      // 官方替代 API：UIContext 作用域的 showDialog（全局 promptAction.showDialog 已废弃）
      this.getUIContext().getPromptAction().showDialog({
        title: '检测到未识别的 USB 手柄',
        message: `已识别为 ${first.name}${extra}，但系统未将其注册为手柄，可能导致按键无响应。\n\n是否切换到 USB 驱动模式？`,
        buttons: [
          { text: '本次跳过', color: '#888888' },
          { text: '启用 USB 驱动', color: '#1F8AFF' }
        ]
      }).then((res: promptAction.ShowDialogSuccessResponse) => {
        if (res.index === 1) {
          this.forceUsbDriverMode();
        }
      }).catch((err: Error) => {
        Logger.warn('StreamPage', '[StreamPage] 未识别 USB 手柄提示对话框关闭异常:', err);
      });
    } catch (err) {
      Logger.warn('StreamPage', '[StreamPage] runUnhandledUsbCheck 异常:', err);
    }
  }
  
  /**
   * 初始化体感助手
   * 从设置加载配置，如果已启用则自动开始监听陀螺仪
   */
  private initializeGyroAssist(): void {
    const settings = this.viewModel.inputSettings;
    if (!settings) return;

    const gyroAssist = GyroAssistService.getInstance();
    gyroAssist.loadSettings({
      sensitivity: settings.gyroSensitivity,
      invertX: settings.gyroInvertX,
      invertY: settings.gyroInvertY,
      activationKey: settings.gyroActivationKey
    });

    // 设置即时发送回调（对齐 Android 的 updateContextWithGyroData → sendControllerInputPacket）
    // 陀螺仪每次数据更新（120Hz）都会通过此回调立即发送融合后的手柄状态
    gyroAssist.setSendCallback((
      deviceId: number,
      buttons: number,
      leftStickX: number,
      leftStickY: number,
      rightStickX: number,
      rightStickY: number,
      leftTrigger: number,
      rightTrigger: number,
      controllerType: number
    ) => {
      if (this.viewModel.isConnected) {
        this.viewModel.sendGamepadState(
          deviceId, buttons, leftStickX, leftStickY,
          rightStickX, rightStickY,
          leftTrigger, rightTrigger, controllerType
        );
      }
    });

    // 设置电脑鼠标模式相对移动回调
    gyroAssist.setMouseMoveCallback((deltaX: number, deltaY: number) => {
      if (this.viewModel.isConnected) {
        MoonBridge.sendMouseMove(deltaX, deltaY);
      }
    });

    PreferencesUtil.get<string>(GYRO_TARGET_PREF_KEY, GYRO_TARGET_RIGHT_STICK)
      .then((mode: string) => {
        gyroAssist.setTargetMode(mode);
      })
      .catch(() => {
        gyroAssist.setTargetMode(GYRO_TARGET_RIGHT_STICK);
      })
      .finally(() => {
        if (settings.gyroAssistEnabled) {
          gyroAssist.setEnabled(true);
        }
      });
  }
  
  /**
   * 处理手柄输入
   */
  private handleGamepadInput(deviceId: number, state: GamepadState): void {
    if (!this.viewModel.isConnected) {
      return;
    }
    
    // 获取控制器类型（默认 Xbox）
    const controllerType = this.controllerTypes.get(deviceId) ?? MoonlightControllerType.XBOX;
    
    // 体感助手：更新激活状态并融合右摇杆
    const gyroAssist = GyroAssistService.getInstance();
    let rsX = state.rightStickX;
    let rsY = state.rightStickY;
    if (gyroAssist.enabled) {
      gyroAssist.updateActivation(state.leftTrigger, state.rightTrigger);
      // 更新存储的手柄状态，供陀螺仪即时发送使用
      gyroAssist.updateGamepadState(
        deviceId,
        state.buttons,
        state.leftStickX,
        state.leftStickY,
        state.rightStickX,
        state.rightStickY,
        state.leftTrigger,
        state.rightTrigger,
        controllerType
      );
      const fused = gyroAssist.fuseRightStick(state.rightStickX, state.rightStickY);
      rsX = fused.x;
      rsY = fused.y;
    }
    
    // 直接发送完整的手柄状态
    this.viewModel.sendGamepadState(
      deviceId,
      state.buttons,
      state.leftStickX,
      state.leftStickY,
      rsX,
      rsY,
      state.leftTrigger,
      state.rightTrigger,
      controllerType
    );
  }
  
  private async initializeDisplay(): Promise<void> {
    try {
      const displayInfo = display.getDefaultDisplaySync();
      const screenWidth = displayInfo.width / displayInfo.densityPixels;
      const screenHeight = displayInfo.height / displayInfo.densityPixels;

      // 更新 ViewModel 显示信息
      this.viewModel.displayInfo.screenWidth = screenWidth;
      this.viewModel.displayInfo.screenHeight = screenHeight;

      // 更新缩放处理器容器尺寸
      this.panZoomHandler.setParentSize(screenWidth, screenHeight);
      
      // 配置窗口
      await this.windowManager?.configureWindow();
    } catch (err) {
      Logger.error('StreamPage', '初始化显示失败:', err);
    }
  }
  
  private hudLogTimer: number = -1;

  private startDetailedHudLogging(): void {
    this.stopDetailedHudLogging();
    Logger.info('StreamHud', '高级 HUD 已开启，自动开始记录串流详细日志');
    this.hudLogTimer = setInterval(() => {
      if (this.pageDisposed || AppStorage.get<string>('piulink_hud_mode') !== 'detailed' || !this.viewModel.isConnected) {
        this.stopDetailedHudLogging();
        return;
      }
      const s = this.viewModel.performanceStats;
      Logger.info('StreamHud', JSON.stringify({
        event: 'stream.hud.detailed_stats',
        platform: 'harmonyos',
        ts_ms: Date.now(),
        fps: s?.fps ?? 0,
        rendered_fps: s?.renderedFps ?? 0,
        host_encode_ms: s?.hostLatency ?? 0,
        decode_ms: s?.latency ?? 0,
        rtt_ms: s?.networkLatency ?? 0,
        bitrate_kbps: s?.bitrate ?? 0,
        packet_loss_pct: s?.packetLoss ?? 0,
        dropped_frames: s?.droppedFrames ?? 0,
      }));
    }, 1000);
  }

  private stopDetailedHudLogging(): void {
    if (this.hudLogTimer !== -1) {
      clearInterval(this.hudLogTimer);
      this.hudLogTimer = -1;
      Logger.info('StreamHud', '高级 HUD 已关闭，停止记录串流详细日志');
    }
  }

  onPageShow(): void {
    if (!this.pageDisposed && !this.streamExiting && this.viewModel.isConnected &&
      AppStorage.get<string>('piulink_hud_mode') === 'detailed' && this.hudLogTimer === -1) {
      this.startDetailedHudLogging();
    }
  }

  private onStreamPageHidden(): void {
    this.stopDetailedHudLogging();
  }

  aboutToDisappear(): void {
    this.stopDetailedHudLogging();
    this.clearAllManagedTimers();
    Logger.info('StreamPage', 'StreamPage aboutToDisappear - cleaning up');

    // 标记销毁：阻止异步启动链路在销毁后重新启用帧率保活
    this.pageDisposed = true;
    this.viewModel.onConnected = null;
    // 兜底复位帧率请求（含注销 XComponent 每帧回调），防高刷请求残留
    this.resetStreamFrameHints();

    // 取消 AI 可用性延时探测，避免页面销毁后回调触发 Toast / 网络请求
    if (this.aiProbeTimer !== null) {
      clearTimeout(this.aiProbeTimer);
      this.aiProbeTimer = null;
    }
    this.threeFingerImeGestureHandler.dispose();
    this.aiKeyNvHttp = null;
    this.streamReportAiService = null;
    this.streamReportAiRequestId++;

    this.stopClipboardSync();
    this.clearFloatingHandleIdleTimer();
    this.releaseActiveDisplayLease();
    if (this.netSceneListener) {
      NetworkBoostService.getInstance().removeSceneListener(this.netSceneListener);
      this.netSceneListener = null;
    }
    
    // 取消未识别 USB 手柄检测定时器
    this.cancelUnhandledUsbDetection();
    
    // 取消生命周期监听与自动重连定时器
    this.lifecycleManager.cancelPendingReconnect();
    this.lifecycleManager.unregisterAppStateListener();
    this.lifecycleManager.unregisterDisplayChangeListener();

    // 停止后台保活（安全兜底）
    this.lifecycleManager.stopBackgroundTask();
    
    // 清理 ViewModel
    this.touchInputHandler.cancelActiveInput();
    this.clearDs5TouchIndicators();
    this.touchInputHandler.setDs5TouchpadSink(null);
    this.touchInputHandler.setDs5TouchpadFeedbackCallback(null);
    this.touchInputHandler.setDs5TouchpadZonePreviewCallback(null);
    this.touchInputHandler.setDs5TouchpadZoneChangedCallback(null);
    this.touchInputHandler.setDs5TouchpadZoneResizingCallback(null);
    this.clearDs5TouchpadZoneVisualState();
    this.viewModel.dispose();
    
    // 清理触摸处理器
    this.touchInputHandler.dispose();
    
    // 停止按键拦截器、鼠标 Monitor 和 DisplaySync
    InputInterceptorService.getInstance().stop();
    this.inputHandler.stopMouseInterceptor();
    this.inputHandler.stopModifierWatchdog();
    this.stopMouseKeepAlive();

    // 停止体感助手
    GyroAssistService.getInstance().dispose();
    
    // 清理手柄监听并重置会话状态（防止内存泄漏和重复绑定）
    this.gamepadManager.setListener(null);
    this.gamepadManager.resetSession();
    
    // 重置自定义按键状态（防止虚拟按键残留）
    this.customKeyManager?.reset();
    
    // 恢复窗口设置
    this.imeManager.hide();
    this.windowManager?.restoreWindow();

    // 恢复系统鼠标光标显示
    try {
      pointer.setPointerVisibleSync(true);
    } catch (_) {}
  }
  
  /**
   * 处理返回按键 - 显示串流菜单而不是直接返回
   * @returns true 表示已处理返回事件，阻止默认行为
   */
  onBackPress(): boolean {
    // 释放所有通过 onKeyEvent 按下但未释放的物理键（防止 ESC 等键卡住）
    this.inputHandler.releaseAllKeys();

    if (this.showStreamReport) {
      this.closeStreamReportAndReturn();
      return true;
    }

    // 如果正在连接中，允许直接返回
    if (this.viewModel.isConnecting) {
      return false;
    }

    // 虚拟 PC 键盘正在显示时，优先收起
    if (this.showVirtualKeyboard) {
      this.showVirtualKeyboard = false;
      return true;
    }

    // 虚拟 WASD 编辑模式时，优先退出编辑
    if (this.wasdEditMode) {
      this.wasdEditMode = false;
      saveVirtualWasdConfig(this.wasdConfig).catch(() => {});
      return true;
    }

    // 3D 视角滑动区编辑模式时，优先退出编辑
    if (this.cameraLookZoneEditMode) {
      this.cameraLookZoneEditMode = false;
      saveCameraLookZoneConfig(this.cameraLookZoneConfig).catch(() => {});
      ToastQueue.show({ message: '3D 视角滑动区已保存', duration: 1500 });
      return true;
    }

    // 自定义按键编辑模式时，优先退出编辑
    if (this.customKeyEditMode) {
      this.customKeyEditMode = false;
      return true;
    }

    // 虚拟手柄编辑模式时，优先保存并退出编辑
    if (this.gamepadEditMode) {
      this.gamepadEditMode = false;
      this.saveGamepadLayout().catch(() => {});
      ToastQueue.show({ message: '虚拟手柄布局已保存', duration: 1500 });
      return true;
    }

    // IME 键盘正在显示时，优先解锁/收起键盘（排除弹出瞬间的误触发）
    if (this.showKeyboardPanel) {
      if (Date.now() - this.imeManager.readyTime <= 500) {
        return true;
      }
      if (this.imePanelLocked) {
        this.imePanelLocked = false;
        this.imeManager.setLocked(false);
        ToastQueue.show({ message: '已解除键盘锁定，再按一次返回键可收起键盘', duration: 1800 });
        return true;
      }
      this.imeManager.hide();
      return true;
    }
    
    // 已连接时，显示串流菜单
    if (this.viewModel.isConnected) {
      this.showStreamMenu();
      return true;  // 阻止默认返回行为
    }
    
    // 其他情况允许返回
    return false;
  }
  
  /**
   * 串流中切换按键反劫持（GameMenuDialog 1x1 卡片），同时写回设置供下次串流使用
   * @returns 实际生效的状态，启动失败等场景返回 false
   */
  private setKeyInterceptorEnabled(enable: boolean): boolean {
    const interceptor = InputInterceptorService.getInstance();
    if (enable) {
      if (!interceptor.isInjectApiAvailable()) {
        ToastQueue.show({ message: '当前设备不支持按键反劫持（需 API 13+）', duration: 2500 });
        return false;
      }
      if (!this.inputHandler.startKeyInterceptor(true)) {
        // 启动失败提示已在 startKeyInterceptor 内弹出
        return false;
      }
      ToastQueue.show({ message: '按键反劫持已开启，物理按键将转发主机', duration: 2000 });
    } else {
      if (interceptor.stop() !== 0) {
        // 原生移除失败：拦截器仍在消费按键。返回实际状态（仍开启）让卡片
        // 保持"反劫持"，下次点击会再次尝试移除；不写设置
        ToastQueue.show({ message: '按键反劫持关闭失败，可再次点击重试', duration: 2500 });
        return true;
      }
      // 拦截器路径按下未释放的键需要补发 KEY_UP，防止主机端卡键
      this.inputHandler.releaseAllKeys();
      ToastQueue.show({ message: '按键反劫持已关闭，手柄 Home 键恢复系统处理', duration: 2500 });
    }
    if (this.viewModel.inputSettings) {
      this.viewModel.inputSettings.enableKeyInterceptor = enable;
    }
    PreferencesUtil.put(SettingsKeys.ENABLE_KEY_INTERCEPTOR, enable).catch(() => {
      // 运行时状态已生效，仅持久化失败：提醒用户下次串流可能沿用旧值
      ToastQueue.show({ message: '设置保存失败，下次串流可能沿用旧值', duration: 2500 });
    });
    return enable;
  }

  private maybeShowEntryGuide(): void {
    PreferencesUtil.get('piulink.stream.entryGuideSeen.v1', false).then((seen) => {
      if (seen || !this.viewModel.isConnected) return;
      PreferencesUtil.put('piulink.stream.entryGuideSeen.v1', true).catch(() => {});
      this.showEntryGuide = true;
      if (this.entryGuideTimer !== -1) {
        clearTimeout(this.entryGuideTimer);
      }
      this.entryGuideTimer = setTimeout(() => {
        this.entryGuideTimer = -1;
        this.showEntryGuide = false;
      }, 6500);
    }).catch(() => {});
  }

  private dismissEntryGuide(): void {
    if (this.entryGuideTimer !== -1) {
      clearTimeout(this.entryGuideTimer);
      this.entryGuideTimer = -1;
    }
    this.showEntryGuide = false;
  }

  private scheduleAutoTextFocusProbe(): void {
    if (!this.viewModel.isConnected || this.showKeyboardPanel || this.showVirtualKeyboard || this.gameLookMode) {
      return;
    }
    if (this.textFocusProbeTimer !== -1) {
      clearTimeout(this.textFocusProbeTimer);
    }
    this.textFocusProbeTimer = setTimeout(() => {
      this.textFocusProbeTimer = -1;
      void this.probeRemoteTextFocus();
    }, 180);
  }

  private async probeRemoteTextFocus(): Promise<void> {
    if (this.textFocusProbing || !this.viewModel.isConnected || this.showKeyboardPanel || this.showVirtualKeyboard) {
      return;
    }
    const target = this.getCompanionTarget();
    const sessionId = this.getActiveSessionId();
    if (!target || !sessionId) return;
    this.textFocusProbing = true;
    try {
      const resp = await HostCompanionService.queryInputStatus(
        target.host,
        target.companionPort,
        sessionId,
        'textFocus',
        target.serverCert
      );
      if (resp && resp['active'] === true && this.viewModel.isConnected && !this.showKeyboardPanel) {
        this.imeManager.show();
      }
    } catch (_err) {
      // ignore transient probe errors
    } finally {
      this.textFocusProbing = false;
    }
  }

  /**
   * 获取当前串流主机的 Companion 连接信息
   */
  private getCompanionTarget(): CompanionTarget | null {
    const computer = ComputerManager.getInstance().getComputer(this.computerId);
    if (!computer) return null;
    const rawAddr = selectBestAddress(computer);
    const parsed = parseAddressAndPort(rawAddr);
    const host = parsed.host || rawAddr;
    if (!host) return null;
    const target: CompanionTarget = {
      host: host,
      httpsPort: computer.httpsPort || 48984,
      companionPort: computer.companionPort || this.companionPort || DEFAULT_COMPANION_PORT,
      serverCert: computer.serverCert || '',
      uuid: computer.uuid
    };
    return target;
  }

  private static readonly UUID_REGEX: RegExp =
    /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

  private getActiveSessionId(): string {
    const fromSession = (this.viewModel.getSession()?.getPreparedRequestId() ?? '').trim();
    if (fromSession.length > 0 && StreamPage.UUID_REGEX.test(fromSession)) {
      if (this.preparedRequestId !== fromSession) {
        this.preparedRequestId = fromSession;
      }
      return fromSession;
    }
    const current = this.preparedRequestId.trim();
    if (current.length > 0 && StreamPage.UUID_REGEX.test(current)) {
      return current;
    }
    return '';
  }

  /**
   * 隐私屏（隐藏被控端）切换（op=6）：等待主机 0x55A1 ACK 确认后再更新开关状态
   */
  private async toggleHostScreenOff(off: boolean): Promise<boolean> {
    const gen = ++this.hostScreenOffPollGen;
    const previous = this.hostScreenOff;
    const requestValue = off ? 1 : 0;
    const expectedAck = off ? 2 : 1;
    const rc = MoonBridge.sendPiuLinkControl(6, requestValue);
    if (rc < 0) {
      if (this.hostScreenOffPollGen === gen) {
        this.hostScreenOff = previous;
        ToastQueue.show({ message: '当前主机或协议版本暂不支持隐私屏控制', duration: 2200 });
      }
      return false;
    }
    ToastQueue.show({ message: off ? '已请求开启隐私屏' : '已请求关闭隐私屏', duration: 1200 });
    const deadline = Date.now() + 1500;
    while (Date.now() < deadline) {
      if (this.hostScreenOffPollGen !== gen || this.pageDisposed) {
        return false;
      }
      const ack = MoonBridge.getPiuLinkControlAck(6);
      if (ack === expectedAck) {
        this.hostScreenOff = off;
        ToastQueue.show({ message: off ? '隐私屏 · 已开启' : '隐私屏 · 已关闭', duration: 1800 });
        return true;
      }
      if (ack === 0) {
        this.hostScreenOff = previous;
        ToastQueue.show({ message: '当前主机或协议版本暂不支持隐私屏控制', duration: 2200 });
        return false;
      }
      await new Promise<void>(resolve => setTimeout(resolve, 50));
    }
    if (this.hostScreenOffPollGen === gen && !this.pageDisposed) {
      this.hostScreenOff = previous;
      ToastQueue.show({ message: '主机未确认隐私屏设置，已保留原状态', duration: 2200 });
    }
    return false;
  }

  /**
   * 断开后锁定主机切换（op=7）：等待主机 0x55A1 ACK 确认后再更新开关状态
   */
  private async toggleLockOnDisconnect(enabled: boolean): Promise<boolean> {
    const gen = ++this.lockOnDisconnectPollGen;
    const previous = this.lockOnDisconnect;
    const requestValue = enabled ? 1 : 0;
    const expectedAck = enabled ? 2 : 1;
    const rc = MoonBridge.sendPiuLinkControl(7, requestValue);
    if (rc < 0) {
      if (this.lockOnDisconnectPollGen === gen) {
        this.lockOnDisconnect = previous;
        ToastQueue.show({ message: '当前主机或协议版本暂不支持断开后自动锁屏', duration: 2200 });
      }
      return false;
    }
    ToastQueue.show({ message: '正在等待主机确认断开后锁屏...', duration: 1200 });
    const deadline = Date.now() + 1500;
    while (Date.now() < deadline) {
      if (this.lockOnDisconnectPollGen !== gen || this.pageDisposed) {
        return false;
      }
      const ack = MoonBridge.getPiuLinkControlAck(7);
      if (ack === expectedAck) {
        this.lockOnDisconnect = enabled;
        PreferencesUtil.put(this.hostPrefKey('lockOnDisconnect'), enabled).catch(() => {});
        ToastQueue.show({ message: enabled ? '断开后锁定主机 · 已开启' : '断开后锁定主机 · 已关闭', duration: 1800 });
        return true;
      }
      if (ack === 0) {
        this.lockOnDisconnect = previous;
        ToastQueue.show({ message: '当前主机或协议版本暂不支持断开后自动锁屏', duration: 2200 });
        return false;
      }
      await new Promise<void>(resolve => setTimeout(resolve, 50));
    }
    if (this.lockOnDisconnectPollGen === gen && !this.pageDisposed) {
      this.lockOnDisconnect = previous;
      ToastQueue.show({ message: '主机未确认断开后锁屏设置，已保留原状态', duration: 2200 });
    }
    return false;
  }

  /**
   * 超级屏（进入 / 退出）
   */
  private async toggleSuperScreen(enter: boolean): Promise<boolean> {
    const target = this.getCompanionTarget();
    if (!target) {
      ToastQueue.show({ message: '未找到当前主机连接信息', duration: 2000 });
      return false;
    }
    const sessionId = this.getActiveSessionId();
    if (!sessionId) {
      ToastQueue.show({ message: '当前串流会话未分配主机显示控制租约，请重连后重试', duration: 2400 });
      return false;
    }
    if (enter) {
      const cfg = this.viewModel.streamConfig;
      const rawW = Math.max(320, Math.min(8192, Math.floor(cfg?.width ?? 1920)));
      const rawH = Math.max(320, Math.min(8192, Math.floor(cfg?.height ?? 1080)));
      const evenW = rawW - (rawW % 2);
      const evenH = rawH - (rawH % 2);
      const fps = Math.max(15, Math.min(240, Math.floor(cfg?.fps ?? 60)));
      const payload: DisplaySessionPayload = {
        sessionId: sessionId,
        action: 'enter-super-screen',
        width: evenW,
        height: evenH,
        fps: fps
      };
      const resp = await HostCompanionService.displaySessionAction(
        target.host,
        target.companionPort,
        payload,
        target.serverCert
      );
      if (resp) {
        this.cachedDisplays = this.mapOutputsToDisplayItems(resp.outputs, []);
        this.superScreenActive = true;
        ToastQueue.show({ message: '已进入超级屏模式', duration: 2000 });
        return true;
      }
      ToastQueue.show({ message: '进入超级屏失败，请确认主机已安装虚拟屏驱动', duration: 2400 });
      return false;
    } else {
      const sessionPayload: DisplaySessionPayload = {
        sessionId: sessionId,
        action: 'exit-super-screen'
      };
      const resp = await HostCompanionService.displaySessionAction(
        target.host,
        target.companionPort,
        sessionPayload,
        target.serverCert
      );
      if (resp) {
        this.cachedDisplays = this.mapOutputsToDisplayItems(resp.outputs, []);
        this.superScreenActive = false;
        ToastQueue.show({ message: '已退出超级屏模式', duration: 2000 });
        return true;
      }
      ToastQueue.show({ message: '退出超级屏失败，主机未确认恢复物理显示器', duration: 2400 });
      return false;
    }
  }

  private mapOutputsToDisplayItems(
    outputs: SessionOutputInfo[],
    displays: CompanionDisplayInfo[]
  ): StreamDisplayItem[] {
    if (outputs.length > 0) {
      return outputs.map((out: SessionOutputInfo): StreamDisplayItem => {
        const matched = displays.find((d: CompanionDisplayInfo) =>
          d.sessionOutputKey === out.key || d.deviceId === out.key || d.name === out.name
        );
        const detail = matched
          ? `${matched.width}×${matched.height} @ ${matched.refreshRate}Hz`
          : (out.active ? '已激活' : '未激活');
        const item: StreamDisplayItem = {
          id: out.key,
          label: out.name || matched?.name || out.key,
          detail: detail,
          isPrimary: matched?.isPrimary ?? false,
          isVirtual: out.virtual || (matched?.isVirtual ?? false),
          isCapturing: out.capture
        };
        return item;
      });
    }
    return displays.map((d: CompanionDisplayInfo): StreamDisplayItem => {
      const item: StreamDisplayItem = {
        id: d.sessionOutputKey || d.deviceId || String(d.captureIndex),
        label: d.name || d.windowsName || `显示器 ${d.captureIndex + 1}`,
        detail: `${d.width}×${d.height} @ ${d.refreshRate}Hz`,
        isPrimary: d.isPrimary,
        isVirtual: d.isVirtual,
        isCapturing: d.isSelected === true
      };
      return item;
    });
  }

  /**
   * 刷新主机屏幕列表
   */
  private async refreshHostDisplays(): Promise<StreamDisplayItem[]> {
    const target = this.getCompanionTarget();
    if (!target) {
      return this.cachedDisplays;
    }
    const seq = ++this.displayRefreshSeq;
    const sessionId = this.getActiveSessionId();
    const sessionResp = sessionId.length > 0
      ? await HostCompanionService.displaySessionAction(
          target.host,
          target.companionPort,
          { sessionId: sessionId, action: 'list' },
          target.serverCert
        )
      : null;
    const displaysResp = await HostCompanionService.listDisplays(
      target.host,
      target.companionPort,
      target.serverCert
    );
    const items = this.mapOutputsToDisplayItems(
      sessionResp?.outputs ?? [],
      displaysResp?.displays ?? []
    );
    if (seq === this.displayRefreshSeq) {
      this.cachedDisplays = items;
    }
    return seq === this.displayRefreshSeq ? items : this.cachedDisplays;
  }

  /**
   * 切换主机捕获显示器
   */
  private async switchCaptureDisplay(outputId: string, label: string): Promise<boolean> {
    const target = this.getCompanionTarget();
    if (!target) {
      ToastQueue.show({ message: '未找到当前主机连接信息', duration: 2000 });
      return false;
    }
    const sessionId = this.getActiveSessionId();
    if (!sessionId) {
      ToastQueue.show({ message: '当前串流会话未分配主机显示控制租约', duration: 2200 });
      return false;
    }
    const payload: DisplaySessionPayload = {
      sessionId: sessionId,
      action: 'capture',
      key: outputId
    };
    const resp = await HostCompanionService.displaySessionAction(
      target.host,
      target.companionPort,
      payload,
      target.serverCert
    );
    if (resp) {
      this.displayRefreshSeq++;
      this.cachedDisplays = this.mapOutputsToDisplayItems(resp.outputs, []);
      ToastQueue.show({ message: `已切换捕获屏幕：${label}`, duration: 1800 });
      return true;
    }
    ToastQueue.show({ message: '切换主机屏幕失败，请确认主机支持多屏控制', duration: 2200 });
    return false;
  }

  /**
   * 扩展虚拟屏
   */
  private async extendVirtualDisplay(): Promise<boolean> {
    const target = this.getCompanionTarget();
    if (!target) {
      ToastQueue.show({ message: '未找到当前主机连接信息', duration: 2000 });
      return false;
    }
    const sessionId = this.getActiveSessionId();
    if (!sessionId) {
      ToastQueue.show({ message: '当前串流会话未分配主机显示控制租约', duration: 2200 });
      return false;
    }
    const payload: DisplaySessionPayload = {
      sessionId: sessionId,
      action: 'extend-virtual'
    };
    const resp = await HostCompanionService.displaySessionAction(
      target.host,
      target.companionPort,
      payload,
      target.serverCert
    );
    if (resp) {
      this.cachedDisplays = this.mapOutputsToDisplayItems(resp.outputs, []);
      ToastQueue.show({ message: '已扩展虚拟屏', duration: 1800 });
      return true;
    }
    ToastQueue.show({ message: '扩展虚拟屏失败，请确认主机已安装虚拟屏驱动', duration: 2400 });
    return false;
  }

  /**
   * 关闭扩展虚拟屏
   */
  private async closeVirtualExtension(): Promise<boolean> {
    const target = this.getCompanionTarget();
    if (!target) {
      ToastQueue.show({ message: '未找到当前主机连接信息', duration: 2000 });
      return false;
    }
    const sessionId = this.getActiveSessionId();
    if (!sessionId) {
      ToastQueue.show({ message: '当前串流会话未分配主机显示控制租约', duration: 2200 });
      return false;
    }
    const payload: DisplaySessionPayload = {
      sessionId: sessionId,
      action: 'close-virtual-extension'
    };
    const resp = await HostCompanionService.displaySessionAction(
      target.host,
      target.companionPort,
      payload,
      target.serverCert
    );
    if (resp) {
      this.cachedDisplays = this.mapOutputsToDisplayItems(resp.outputs, []);
      ToastQueue.show({ message: '已关闭扩展虚拟屏', duration: 1800 });
      return true;
    }
    ToastQueue.show({ message: '关闭扩展虚拟屏失败', duration: 2200 });
    return false;
  }

  /**
   * 一键发送系统剪贴板文本到主机（优先 HostCompanionService，失败回退 ClipboardBridge）
   */
  private async syncClipboardToHost(): Promise<void> {
    const granted = await this.ensureClipboardPermissionGranted();
    if (!granted) {
      ToastQueue.show({ message: '未授予剪贴板权限，无法读取剪贴板', duration: 2000 });
      return;
    }
    let text = '';
    try {
      const sysBoard = pasteboard.getSystemPasteboard();
      const data = await sysBoard.getData();
      text = data?.getPrimaryText() || '';
    } catch (err) {
      Logger.warn('StreamPage', `读取系统剪贴板失败: ${(err as Error).message}`);
      ToastQueue.show({ message: '读取系统剪贴板失败', duration: 2000 });
      return;
    }
    if (!text) {
      ToastQueue.show({ message: '系统剪贴板暂无文本内容', duration: 1800 });
      return;
    }

    const privacyFilter = await PreferencesUtil.get<boolean>(SettingsKeys.CLIPBOARD_PRIVACY_FILTER, true);
    if (privacyFilter && isSensitiveClipboardText(text)) {
      ToastQueue.show({
        message: '已拦截疑似敏感密钥/令牌内容（可在设置中关闭剪贴板隐私过滤）',
        duration: 2400
      });
      return;
    }

    const target = this.getCompanionTarget();
    const sessionId = this.getActiveSessionId();
    if (target && sessionId.length > 0) {
      let expectedSeq: number | null = this.remoteClipboardSequence;
      if (expectedSeq === null) {
        const currentState = await HostCompanionService.syncClipboard(
          target.host,
          target.companionPort,
          sessionId,
          undefined,
          undefined,
          target.serverCert
        );
        if (currentState !== null && typeof currentState.sequence === 'number') {
          this.remoteClipboardSequence = currentState.sequence;
          expectedSeq = currentState.sequence;
        }
      }

      if (expectedSeq !== null) {
        let resp = await HostCompanionService.syncClipboard(
          target.host,
          target.companionPort,
          sessionId,
          expectedSeq,
          text,
          target.serverCert
        );
        if (resp !== null && typeof resp.sequence === 'number') {
          this.remoteClipboardSequence = resp.sequence;
        }
        if (resp !== null && resp.applied === true) {
          ToastQueue.show({ message: '已发送剪贴板文本到主机', duration: 1800 });
          return;
        }
        if (resp !== null && resp.applied === false && typeof resp.sequence === 'number') {
          const retryResp = await HostCompanionService.syncClipboard(
            target.host,
            target.companionPort,
            sessionId,
            resp.sequence,
            text,
            target.serverCert
          );
          if (retryResp !== null && typeof retryResp.sequence === 'number') {
            this.remoteClipboardSequence = retryResp.sequence;
          }
          if (retryResp !== null && retryResp.applied === true) {
            ToastQueue.show({ message: '已发送剪贴板文本到主机', duration: 1800 });
            return;
          }
          ToastQueue.show({ message: '主机剪贴板同步冲突，请稍后重试', duration: 2200 });
          return;
        }
        if (resp !== null) {
          ToastQueue.show({ message: '主机未确认应用剪贴板内容，请稍后重试', duration: 2200 });
          return;
        }
      }
    }

    // 回退到 Sunshine 串流控制通道剪贴板帧
    try {
      const payload = StringUtil.stringToUint8Array(text);
      const token = Math.floor(Math.random() * 0x7FFFFFFF) + 1;
      const frame = ClipboardWireFrame.build(ClipboardWireFrame.KIND_TEXT, token, payload);
      const rc = sendClipboardData(frame);
      if (rc >= 0) {
        ToastQueue.show({ message: '已通过串流通道发送剪贴板文本', duration: 1800 });
      } else {
        ToastQueue.show({ message: '发送剪贴板失败，主机未启用剪贴板同步', duration: 2200 });
      }
    } catch (err) {
      Logger.warn('StreamPage', `剪贴板回退发送失败: ${(err as Error).message}`);
      ToastQueue.show({ message: '发送剪贴板失败', duration: 2000 });
    }
  }

  /**
   * 锁屏自动解锁（手动点击或连接成功后 best-effort 触发）
   */
  private async triggerAutoUnlock(silent: boolean = false): Promise<void> {
    const target = this.getCompanionTarget();
    if (!target) {
      if (!silent) {
        ToastQueue.show({ message: '未找到当前主机信息', duration: 2000 });
      }
      return;
    }
    const credential = await AutoUnlockService.getCredential(this.context, target.uuid);
    this.hasAutoUnlockCredential = credential.length > 0;
    if (!credential) {
      if (!silent) {
        ToastQueue.show({ message: '未配置当前主机的锁屏解锁凭据', duration: 2200 });
      }
      return;
    }
    const result = await AutoUnlockService.triggerAutoUnlock(
      target.host,
      target.httpsPort,
      target.companionPort,
      credential,
      target.serverCert
    );
    if (!silent || result.ok) {
      ToastQueue.show({ message: result.message, duration: 2200 });
    }
  }

  /**
   * 断开/退出串流时释放已激活的虚拟屏/超级屏租约
   */
  private releaseActiveDisplayLease(): void {
    if (!this.preparedRequestId) return;
    const reqId = this.preparedRequestId;
    this.preparedRequestId = '';
    this.superScreenActive = false;
    const target = this.getCompanionTarget();
    if (!target) return;
    HostCompanionService.releaseDisplayLease(
      target.host,
      target.companionPort,
      reqId,
      'abort',
      target.serverCert
    ).catch((err: Error) => {
      Logger.warn('StreamPage', `releaseDisplayLease 失败: ${err.message}`);
    });
  }

  private hostPrefKey(key: string): string {
    const hostId = (this.computerId || 'default').trim().toLowerCase();
    return `piulink.host.${hostId}.${key}`;
  }

  private setLocalCursorVisible(show: boolean): void {
    this.viewModel.showLocalCursor = show;
    PreferencesUtil.put(this.hostPrefKey('showLocalCursor'), show).catch(() => {});
    try {
      pointer.setPointerVisibleSync(show);
    } catch (_) {}
    ToastQueue.show({ message: show ? '已开启本地光标' : '已隐藏本地光标', duration: 1600 });
  }

  private clampCursorScale(scalePercent: number): number {
    if (!Number.isFinite(scalePercent)) {
      return 100;
    }
    return Math.max(1, Math.min(200, Math.round(scalePercent)));
  }

  private getCursorVisualScale(): number {
    return this.clampCursorScale(this.cursorScalePercent) / 100;
  }

  private setCursorScalePercent(scalePercent: number): void {
    const clamped = this.clampCursorScale(scalePercent);
    this.cursorScalePercent = clamped;
    PreferencesUtil.put(CURSOR_SCALE_PREF_KEY, clamped).catch(() => {});
    PreferencesUtil.put(this.hostPrefKey('cursorScalePercent'), clamped).catch(() => {});
  }

  private setNetworkWarningsEnabled(enabled: boolean): void {
    this.disableWarnings = !enabled;
    this.lifecycleManager.setDisableWarnings(this.disableWarnings);
    PreferencesUtil.put(SettingsKeys.DISABLE_WARNINGS, this.disableWarnings).catch(() => {});
    ToastQueue.show({ message: enabled ? '已开启网络质量警告' : '已关闭网络质量警告', duration: 1600 });
  }

  private setBackgroundTaskEnabled(enabled: boolean): void {
    this.enableBackgroundTask = enabled;
    this.lifecycleManager.setEnableBackgroundTask(enabled);
    PreferencesUtil.put(SettingsKeys.ENABLE_BACKGROUND_TASK, enabled).catch(() => {});
    if (enabled) {
      this.lifecycleManager.startBackgroundTask(this.context, this.appName || undefined).catch(() => {});
    } else {
      this.lifecycleManager.stopBackgroundTask().catch(() => {});
    }
    ToastQueue.show({ message: enabled ? '已开启后台保活' : '已关闭后台保活', duration: 1600 });
  }

  private setAutoPipEnabled(enabled: boolean): void {
    this.autoPipEnabled = enabled;
    PreferencesUtil.put(this.hostPrefKey('autoPip'), enabled).catch(() => {});
    ToastQueue.show({ message: enabled ? '已开启自动画中画' : '已关闭自动画中画', duration: 1600 });
  }

  /**
   * 构建游戏菜单回调（从 showStreamMenu 提取，减少嵌套层级）
   */
  private buildGameMenuCallbacks(): GameMenuCallbacks {
    return {
      onDismiss: () => {
        this.handleGameMenuDismissed();
      },
      onDisconnect: () => {
        this.gameMenuDialogController?.close();
        this.stopStreaming();
      },
      onQuitGame: () => {
        this.gameMenuDialogController?.close();
        this.quitGameAndReturn();
      },
      onTouchModeChanged: (mode: string) => {
        this.setTouchMode(mode);
      },
      onOpenShortcutEditor: () => {
        this.gameMenuDialogController?.close();
        this.scheduleManagedTimeout(() => this.showShortcutEditor(), 300);
      },
      onEditShortcut: (shortcut) => {
        this.gameMenuDialogController?.close();
        this.scheduleManagedTimeout(() => this.showShortcutEditor(shortcut), 300);
      },
      onDeleteShortcut: (shortcut) => {
        ToastQueue.show({ message: `快捷键 "${shortcut.name}" 已删除` });
      },
      onSendSuperCmd: (cmdId: string) => {
        this.sendSuperCmd(cmdId);
      },
      onForceUsbDriver: () => {
        this.forceUsbDriverMode();
      },
      onToggleKeyboard: () => {
        if (this.useVirtualKeyboard) {
          this.showVirtualKeyboard = !this.showVirtualKeyboard;
        } else {
          this.pendingShowIME = true;
        }
      },
      onToggleCustomKeys: () => {
        this.setCustomKeysVisible(!this.showCustomKeys);
        if (this.showCustomKeys) {
          // 延迟刷新命中测试区域（参见 ARKUI_TOUCH_HANDLING_LESSONS.md）
          this.scheduleManagedTimeout(() => { this.customKeyHitReady += 1; }, 100);
        }
      },
      onEditCustomKeys: () => {
        this.setCustomKeysVisible(true);
        this.customKeyEditMode = true;
        // 延迟刷新命中测试区域
        this.scheduleManagedTimeout(() => { this.customKeyHitReady += 1; }, 100);
      },
      onExportCustomKeys: () => {
        this.customKeyManager?.exportProfile();
      },
      onImportCustomKeys: () => {
        this.customKeyManager?.importProfile();
      },
      onToggleMouseEmulation: () => {
        this.gamepadManager.toggleMouseEmulation();
        const active = this.gamepadManager.isMouseEmulationActive();
        ToastQueue.show({
          message: active ? '手柄鼠标模拟已开启' : '手柄鼠标模拟已关闭',
          duration: 2000
        });
      },
      onToggleKeyInterceptor: (enable: boolean): boolean => {
        return this.setKeyInterceptorEnabled(enable);
      },
      onControllerOpacityChange: (opacity: number) => {
        this.controllerOpacityValue = opacity;
        VirtualControllerOverlay.saveOpacity(opacity);
        PreferencesUtil.put(SettingsKeys.OSC_OPACITY, Math.round(opacity * 100)).catch(() => {});
      },
      onControllerScaleChange: (scale: number) => {
        this.controllerScaleValue = scale;
        VirtualControllerOverlay.saveScale(scale);
      },
      onTouchPassthroughChange: (enabled: boolean) => {
        this.touchPassthrough = enabled;
      },
      onClose: () => {
        this.gameMenuDialogController?.close();
        if (this.pendingShowIME) {
          this.pendingShowIME = false;
          this.scheduleManagedTimeout(() => this.imeManager.show(), 300);
        }
      },
      onUnlockOverlay: () => {
        this.viewModel.overlayState.config.isLocked = false;
        this.viewModel.overlayState.configVersion++;
        AppStorage.setOrCreate('perf_overlay_locked', false);
        PreferencesUtil.put(SettingsKeys.PERF_OVERLAY_LOCKED, false).catch(() => {});
        ToastQueue.show({ message: '已解锁覆盖层', duration: 1500 });
        this.gameMenuDialogController?.close();
      },
      onToggleWindowMode: async () => {
        await this.windowManager?.toggleWindowMode();
        await this.recalculateXComponentSize();
      },
      onTogglePanZoom: () => {
        this.isTouchOverrideEnabled = !this.isTouchOverrideEnabled;
        ToastQueue.show({
          message: this.isTouchOverrideEnabled ? '画面缩放已开启，双指捏合缩放画面' : '画面缩放已关闭',
          duration: 2000
        });
      },
      onResetPanZoom: () => {
        this.panZoomHandler.reset();
        ToastQueue.show({ message: '缩放已重置', duration: 1500 });
      },
      onSwitchCustomKeyProfile: async (name: string) => {
        this.customKeyManager?.reset();
        const profile = await CustomKeyStore.switchProfile(name);
        if (profile) {
          this.customKeyProfileVersion++;
          // 保存按 hostUuid + appId 隔离的游戏→配置关联
          if (this.appId > 0) {
            PreferencesUtil.put(this.hostPrefKey(`customKeyProfile.${this.appId}`), profile.name).catch(() => {});
          }
        }
      },
      onToggleHostScreenOff: async (off: boolean): Promise<boolean> => {
        return await this.toggleHostScreenOff(off);
      },
      onToggleLockOnDisconnect: async (enabled: boolean): Promise<boolean> => {
        return await this.toggleLockOnDisconnect(enabled);
      },
      onHudModeChanged: (mode: string) => {
        if (mode === 'detailed') {
          this.startDetailedHudLogging();
        } else {
          this.stopDetailedHudLogging();
        }
      },
      onToggleSuperScreen: async (enter: boolean): Promise<boolean> => {
        return await this.toggleSuperScreen(enter);
      },
      onRefreshDisplays: async (): Promise<StreamDisplayItem[]> => {
        return await this.refreshHostDisplays();
      },
      onSwitchCaptureDisplay: async (outputId: string, label: string): Promise<boolean> => {
        return await this.switchCaptureDisplay(outputId, label);
      },
      onExtendVirtualDisplay: async (): Promise<boolean> => {
        return await this.extendVirtualDisplay();
      },
      onCloseVirtualExtension: async (): Promise<boolean> => {
        return await this.closeVirtualExtension();
      },
      onTouchpadSensitivityChange: (sensitivity: number) => {
        this.touchpadSensitivity = sensitivity;
        this.touchInputHandler.setSensitivity(sensitivity);
        PreferencesUtil.put(this.hostPrefKey('touchpadSensitivity'), sensitivity).catch(() => {});
      },
      onToggleLocalCursor: (show: boolean) => {
        this.setLocalCursorVisible(show);
      },
      onCursorScaleChange: (scalePercent: number) => {
        this.setCursorScalePercent(scalePercent);
      },
      onSyncClipboard: async (): Promise<void> => {
        await this.syncClipboardToHost();
      },
      onToggleNetworkWarnings: (enabled: boolean) => {
        this.setNetworkWarningsEnabled(enabled);
      },
      onToggleHdr: () => {
        this.viewModel.getSession()?.sendKeys([VirtualKey.VK_LWIN, VirtualKey.VK_MENU, VirtualKey.VK_B]);
        ToastQueue.show({ message: '已发送 HDR 切换组合键 (Win+Alt+B)', duration: 1800 });
      },
      onTriggerAutoUnlock: async (): Promise<void> => {
        await this.triggerAutoUnlock(false);
      },
      onToggleBackgroundTask: (enabled: boolean) => {
        this.setBackgroundTaskEnabled(enabled);
      },
      onToggleAutoPip: (enabled: boolean) => {
        this.setAutoPipEnabled(enabled);
      },
      onToggleGameLook: (enabled: boolean) => {
        this.setGameLookMode(enabled, true);
      },
      onToggleVirtualWasd: (enabled: boolean) => {
        if (!enabled && this.wasdEditMode) {
          this.wasdEditMode = false;
          saveVirtualWasdConfig(this.wasdConfig).catch(() => {});
        }
        this.showVirtualWasd = enabled;
        PreferencesUtil.put('piulink.virtualWasd.visible', enabled).catch(() => {});
      },
      onEditWasdLayout: () => {
        this.showVirtualWasd = true;
        PreferencesUtil.put('piulink.virtualWasd.visible', true).catch(() => {});
        this.wasdEditMode = true;
        ToastQueue.show({ message: '已进入按键编辑模式：拖动摇杆调整位置、大小和透明度', duration: 2200 });
      },
      onToggleCameraLookZone: (enabled: boolean) => {
        if (!enabled && this.cameraLookZoneEditMode) {
          this.cameraLookZoneEditMode = false;
          saveCameraLookZoneConfig(this.cameraLookZoneConfig).catch(() => {});
        }
        this.showCameraLookZone = enabled;
        PreferencesUtil.put(CAMERA_LOOK_ZONE_VISIBLE_PREF_KEY, enabled).catch(() => {});
        if (enabled) {
          ToastQueue.show({
            message: `3D 视角滑动区已开启（${cameraLookModeLabel(this.cameraLookZoneConfig.mode)}）`,
            duration: 1800
          });
        }
      },
      onEditCameraLookZone: () => {
        this.showCameraLookZone = true;
        PreferencesUtil.put(CAMERA_LOOK_ZONE_VISIBLE_PREF_KEY, true).catch(() => {});
        this.cameraLookZoneEditMode = true;
        ToastQueue.show({ message: '已进入 3D 视角滑动区编辑：拖动移位、右下角缩放、顶部切换模式', duration: 2200 });
      },
      onApplyKeysPreset: (presetId: string) => {
        this.applyKeysPreset(presetId).catch(() => {});
      },
      onOpenRightDockEditor: () => {
        this.scheduleManagedTimeout(() => this.openRightDockEditor(), 260);
      },
      onToggleBottomShortcutBar: (visible: boolean) => {
        this.setBottomShortcutBarVisible(visible);
      },
      onToggleFloatingHandleAutoDim: (enabled: boolean) => {
        this.floatingHandleAutoDim = enabled;
        PreferencesUtil.put(FLOATING_HANDLE_AUTO_DIM_PREF_KEY, enabled).catch(() => {});
        if (!enabled) {
          this.clearFloatingHandleIdleTimer();
          this.floatingHandlesDimmed = false;
        } else {
          this.resetFloatingHandleIdleTimer();
        }
      },
      onToggleHideLeftFloatingBall: (hidden: boolean) => {
        if (hidden && this.hideRightQuickDock) {
          ToastQueue.show({ message: '请至少保留左侧悬浮球或右侧快捷栏其中一个入口', duration: 2200 });
          return;
        }
        this.hideLeftFloatingBall = hidden;
        PreferencesUtil.put(FLOATING_HANDLE_HIDE_LEFT_PREF_KEY, hidden).catch(() => {});
        if (hidden) {
          ToastQueue.show({ message: '已隐藏左侧悬浮球，可通过右侧快捷栏随时打开菜单恢复', duration: 2200 });
        }
      },
      onToggleHideRightQuickDock: (hidden: boolean) => {
        if (hidden && this.hideLeftFloatingBall) {
          ToastQueue.show({ message: '请至少保留左侧悬浮球或右侧快捷栏其中一个入口', duration: 2200 });
          return;
        }
        this.hideRightQuickDock = hidden;
        PreferencesUtil.put(FLOATING_HANDLE_HIDE_RIGHT_PREF_KEY, hidden).catch(() => {});
        if (hidden) {
          ToastQueue.show({ message: '已隐藏右侧快捷栏，可通过左侧悬浮球打开菜单或设置页恢复', duration: 2200 });
        }
      },
      onChangeScreenOrientation: (mode: 'auto' | 'landscape' | 'portrait') => {
        this.applyScreenOrientation(mode);
      },
      onEditGamepadPosition: () => {
        if (!this.viewModel.showController) {
          this.viewModel.toggleController();
        }
        this.gamepadEditMode = true;
        ToastQueue.show({ message: '已进入手柄布局编辑：拖动画面调整位置、大小和透明度', duration: 2200 });
      },
      onResetGamepadPosition: () => {
        this.resetGamepadLayout();
      },
      onApplyGamepadPreset: (presetId: string, mirrorX: boolean) => {
        this.controllerMirrorX = mirrorX;
        PreferencesUtil.put('piulink.controller.mirrorX', mirrorX).catch(() => {});
        if (!this.viewModel.showController) this.viewModel.toggleController();
        const label = presetId === 'builtin_gamepad_1' ? '紧凑布局'
          : (presetId === 'builtin_gamepad_2' ? '左手模式' : '标准布局');
        ToastQueue.show({ message: `已应用手柄预设 · ${label}`, duration: 1600 });
      },
      onOpenInStreamTransfer: () => {
        this.scheduleManagedTimeout(() => this.openInStreamTransferDialog(), 240);
      }
    };
  }

  private handleGameMenuDismissed(): void {
    this.gameMenuDialogController = null;
    // 键鼠状态在此恢复；焦点恢复不在此做——onWillDismiss/onDismiss 时
    // CustomDialog 尚在移除中，过早抢焦会覆盖弹层，改由控制器
    // onDidDisappear（弹窗真正移除后）触发 requestStreamFocus
    if (!this.menuMouseSuspended) return;
    this.menuMouseSuspended = false;
    // 菜单打开期间按键被强制释放过，恢复前对账仍按下的键
    this.inputHandler.reconcileKeyState();
    this.resumeMouseInterceptor();
  }

  /**
   * 三修饰键本地热键处理（Ctrl+Alt+Shift+{Q,S,X}，对齐 Android Game.java handleSpecialKeys）
   */
  private handleStreamHotkey(action: StreamHotkeyAction): void {
    switch (action) {
      case StreamHotkeyAction.QUIT:
        // 与菜单「断开连接」一致：结束串流，远端游戏继续运行
        this.stopStreaming();
        break;
      case StreamHotkeyAction.TOGGLE_OVERLAY:
        this.viewModel.toggleOverlay();
        break;
      case StreamHotkeyAction.HELP:
        this.showHotkeyHelpDialog();
        break;
      default:
        break;
    }
  }

  /**
   * 快捷键帮助对话框（对齐 Android 原版 Ctrl+Alt+Shift+X 帮助浮层）
   *
   * 与串流菜单同一套保护：打开前暂停鼠标输入、暂停反劫持拦截器
   * （两者都不感知应用弹窗——C++ Monitor 与拦截器回调会把鼠标/按键
   * 继续送进游戏，对话框也收不到 Enter/Esc），并释放全部按键防主机卡键；
   * 关闭（含异常路径）后 closeHotkeyHelpDialog 统一恢复。
   */
  private showHotkeyHelpDialog(): void {
    const interceptorWasActive = InputInterceptorService.getInstance().isActive();
    if (interceptorWasActive && !this.inputHandler.stopKeyInterceptor()) {
      // 原生移除失败 = 拦截器仍在消费按键，对话框收不到键盘输入，放弃打开
      Logger.warn('StreamPage', '快捷键帮助：反劫持拦截器停止失败，取消打开帮助');
      ToastQueue.show({ message: '反劫持停止失败，暂无法打开快捷键帮助', duration: 2500 });
      return;
    }
    this.hotkeyHelpVisible = true;
    this.inputHandler.stopMouseInterceptor();
    this.stopMouseKeepAlive();
    // 热键自身触发的释放：目标键（X）可能仍被按住，保留认领以消费
    // 弹窗期间的重复 KEY_DOWN，关闭时经 reconcileHotkeyClaims 对账
    this.inputHandler.releaseAllKeys(true);
    const sessionAtOpen = this.viewModel.getSession();
    this.getUIContext().getPromptAction().showDialog({
      title: '⌨️ 串流快捷键',
      message: '双击菜单键（默认 ESC）：打开串流菜单\n'
        + 'Ctrl+Alt+Shift+Q：断开连接\n'
        + 'Ctrl+Alt+Shift+S：切换性能监控\n'
        + 'Ctrl+Alt+Shift+X：显示本帮助',
      buttons: [{ text: '知道了', color: '#1F8AFF' }]
    }).then((): void => {
      this.closeHotkeyHelpDialog(interceptorWasActive, sessionAtOpen);
    }).catch((err: Error): void => {
      Logger.warn('StreamPage', '快捷键帮助对话框关闭异常:', err);
      this.closeHotkeyHelpDialog(interceptorWasActive, sessionAtOpen);
    });
  }

  /**
   * 帮助对话框关闭后的统一恢复（成功与异常路径共用，对齐 handleGameMenuDismissed）
   */
  private closeHotkeyHelpDialog(interceptorWasActive: boolean, sessionAtOpen: StreamingSession | null): void {
    this.hotkeyHelpVisible = false;
    if (this.pageDisposed || this.streamExiting) {
      // 页面已销毁 / 退出串流流程已开始：不再恢复任何输入——战报页/列表页
      // 需要物理按键，teardown 期间的恢复无意义（含跨会话分支）
      return;
    }
    if (this.viewModel.getSession() !== sessionAtOpen) {
      // 浮层跨重连留存：按键拦截器不按旧会话状态重启（新会话启动流程已接管）
      if (this.viewModel.isStopping) {
        // 连续重连的 teardown 期间关闭：挂起待恢复标记，本次重连 CONNECTED
        // 时由 onConnected 补做；退出串流场景由后台 teardown 回调完成时丢弃
        this.pendingHotkeyDialogRecovery = true;
        return;
      }
      if (this.viewModel.isConnected) {
        // 已连接：立即补做被弹窗守卫拦下的恢复
        this.finishHotkeyDialogRecovery(interceptorWasActive);
      } else {
        // CONNECTING（CONNECTED 等首帧翻转）：挂起待恢复标记，onConnected 处补做
        this.pendingHotkeyDialogRecovery = true;
      }
      return;
    }
    if (this.viewModel.isStopping || !this.viewModel.isConnected) {
      // 停止流程进行中（重连的静默停止 teardown）或已断开（非正常断开保留
      // 会话、显示错误对话框）：挂起待恢复标记，CONNECTED 翻转时由
      // onConnected 补做对账/鼠标/复焦；退出串流的 teardown 完成后由后台
      // 停止回调丢弃标记
      this.pendingHotkeyDialogRecovery = true;
      return;
    }
    this.finishHotkeyDialogRecovery(interceptorWasActive);
  }

  /**
   * 帮助浮层关闭后的输入恢复（同会话关闭与跨重连留存共用）
   *
   * 对账热键认领与按键状态；拦截器优先补启动被浮层搁置的重连启动
   * （按当前设置），否则按浮层前的运行状态恢复；最后恢复鼠标与焦点。
   * 鼠标挂起由 menuMouseSuspended / hotkeyHelpVisible 共同表达，
   * 清 hotkeyHelpVisible 后 resumeMouseInterceptor 自带守卫判定。
   */
  private finishHotkeyDialogRecovery(interceptorWasActive: boolean): void {
    // 浮层显示期间页面收不到按键，先对账热键认领（目标键可能在弹窗期间已松开）
    this.inputHandler.reconcileHotkeyClaims();
    // 浮层显示期间按键被强制释放过，恢复前对账仍被物理按住的键
    this.inputHandler.reconcileKeyState();
    if (this.pendingHotkeyInterceptorStart) {
      // 重连曾因浮层显示跳过启动：按当前设置补启动
      this.pendingHotkeyInterceptorStart = false;
      this.inputHandler.startKeyInterceptor();
      this.inputHandler.startModifierWatchdog();
    } else if (interceptorWasActive) {
      // 非强制启动：帮助显示期间用户可能在菜单里显式关闭过反劫持，
      // 恢复与否由当前设置决定（设置关闭时本调用直接返回）
      this.inputHandler.startKeyInterceptor();
    }
    this.resumeMouseInterceptor();
    this.requestStreamFocus();
  }

  /**
   * 显示串流菜单
   */
  private handleRightDockAction(item: RightDockItem): void {
    if (!this.viewModel.isConnected) return;
    const session = this.viewModel.getSession();
    if (item.type === 'shortcut') {
      if (session && item.keyCodes.length > 0) {
        session.sendKeys(rightDockKeysFromChord(item.keyCodes[0], item.modifiers));
      }
      return;
    }
    switch (item.action) {
      case 'keyboard':
        if (this.useVirtualKeyboard) {
          this.showVirtualKeyboard = !this.showVirtualKeyboard;
        } else {
          this.imeManager.show();
        }
        break;
      case 'show_desktop':
        session?.sendKeys([VirtualKey.VK_LWIN, 0x44]);
        break;
      case 'screenshot':
        session?.sendKeys([VirtualKey.VK_LWIN, 0x10, 0x53]);
        break;
      case 'print_screen':
        session?.sendKeys([0x2C]);
        break;
      case 'task_view':
        session?.sendKeys([VirtualKey.VK_LWIN, VirtualKey.VK_TAB]);
        break;
      case 'window_next':
        session?.sendKeys([0x12, VirtualKey.VK_TAB]);
        break;
      case 'window_previous':
        session?.sendKeys([0x12, 0x10, VirtualKey.VK_TAB]);
        break;
      case 'close_window':
        session?.sendKeys([0x12, VirtualKey.VK_F4]);
        break;
      case 'task_manager':
        session?.sendKeys([VirtualKey.VK_CONTROL, 0x10, VirtualKey.VK_ESCAPE]);
        break;
      case 'stats': {
        const cur = (AppStorage.get<string>('piulink_hud_mode') ?? (this.viewModel.showOverlay ? 'simple' : 'off'));
        const next = cur === 'off' ? 'simple' : (cur === 'simple' ? 'detailed' : 'off');
        AppStorage.setOrCreate('piulink_hud_mode', next);
        this.viewModel.showOverlay = next !== 'off';
        if (this.viewModel.overlayState?.config) {
          this.viewModel.overlayState.configVersion++;
        }
        if (next === 'detailed') {
          this.startDetailedHudLogging();
          ToastQueue.show({ message: '性能浮层 · 高级（自动记录日志）', duration: 1500 });
        } else {
          this.stopDetailedHudLogging();
          ToastQueue.show({ message: next === 'simple' ? '性能浮层 · 简单' : '性能浮层 · 已关闭', duration: 1200 });
        }
        break;
      }
      case 'mouse_mode':
        if (this.gameLookMode) {
          this.setGameLookMode(false, false);
        }
        this.setTouchMode(
          this.viewModel.touchMode === TouchMode.TRACKPAD
            ? TouchMode.DIRECT
            : TouchMode.TRACKPAD
        );
        ToastQueue.show({
          message: this.viewModel.touchMode === TouchMode.TRACKPAD
            ? '已切换触控板模式 · 单指移动 / 双指右键与滚动'
            : '已切换直触模式 · 点哪按哪 / 长按右键',
          duration: 1800
        });
        break;
      case 'game_look':
        this.setGameLookMode(!this.gameLookMode, true);
        break;
      case 'virtual_wasd':
        if (this.showVirtualWasd && this.wasdEditMode) {
          this.wasdEditMode = false;
          saveVirtualWasdConfig(this.wasdConfig).catch((err: Error) => {
            Logger.warn('StreamPage', `Failed to save virtual WASD config: ${err?.message ?? err}`);
            ToastQueue.show({ message: '保存虚拟摇杆配置失败', duration: 1800 });
          });
        }
        this.showVirtualWasd = !this.showVirtualWasd;
        PreferencesUtil.put('piulink.virtualWasd.visible', this.showVirtualWasd).catch((err: Error) => {
          Logger.warn('StreamPage', `Failed to save virtual WASD visibility: ${err?.message ?? err}`);
          ToastQueue.show({ message: '保存虚拟摇杆开关失败', duration: 1800 });
        });
        break;
      case 'edit_controls':
        this.showVirtualWasd = true;
        PreferencesUtil.put('piulink.virtualWasd.visible', true).catch((err: Error) => {
          Logger.warn('StreamPage', `Failed to save virtual WASD visibility: ${err?.message ?? err}`);
          ToastQueue.show({ message: '保存虚拟摇杆开关失败', duration: 1800 });
        });
        this.wasdEditMode = !this.wasdEditMode;
        if (!this.wasdEditMode) {
          saveVirtualWasdConfig(this.wasdConfig).catch((err: Error) => {
            Logger.warn('StreamPage', `Failed to save virtual WASD config: ${err?.message ?? err}`);
            ToastQueue.show({ message: '保存虚拟摇杆配置失败', duration: 1800 });
          });
        } else {
          ToastQueue.show({ message: '已进入按键编辑模式：拖动摇杆调整位置、大小和透明度', duration: 2200 });
        }
        break;
      case 'menu':
        this.showStreamMenu();
        break;
      case 'shortcut_bar':
        this.setBottomShortcutBarVisible(!this.showBottomShortcutBar);
        break;
      case 'custom_keys':
        this.setCustomKeysVisible(!this.showCustomKeys);
        break;
      default:
        break;
    }
  }

  private setCustomKeysVisible(visible: boolean): void {
    this.showCustomKeys = visible;
    PreferencesUtil.put('piulink.customKeys.visible', visible).catch((err: Error) => {
      Logger.warn('StreamPage', `Failed to save custom keys visibility: ${err?.message ?? err}`);
      ToastQueue.show({ message: '保存自定义按键开关失败', duration: 1800 });
    });
  }

  private setBottomShortcutBarVisible(visible: boolean): void {
    this.showBottomShortcutBar = visible;
    if (visible) {
      this.bottomBarCollapsed = false;
    }
    PreferencesUtil.put(BOTTOM_SHORTCUT_BAR_PREF_KEY, visible).catch((err: Error) => {
      Logger.warn('StreamPage', `Failed to save bottom shortcut bar visibility: ${err?.message ?? err}`);
      ToastQueue.show({ message: '保存底部快捷栏开关失败', duration: 1800 });
    });
  }

  private clearFloatingHandleIdleTimer(): void {
    if (this.floatingHandleIdleTimer !== -1) {
      clearTimeout(this.floatingHandleIdleTimer);
      this.floatingHandleIdleTimer = -1;
    }
  }

  private resetFloatingHandleIdleTimer(): void {
    this.clearFloatingHandleIdleTimer();
    this.floatingHandlesDimmed = false;
    if (!this.floatingHandleAutoDim || this.pageDisposed) {
      return;
    }
    this.floatingHandleIdleTimer = setTimeout(() => {
      this.floatingHandleIdleTimer = -1;
      if (!this.pageDisposed && this.floatingHandleAutoDim) {
        this.floatingHandlesDimmed = true;
      }
    }, FLOATING_HANDLE_IDLE_MS);
  }

  private applyScreenOrientation(mode: 'auto' | 'landscape' | 'portrait'): void {
    this.screenOrientationMode = mode;
    PreferencesUtil.put(STREAM_ORIENTATION_MODE_PREF_KEY, mode).catch(() => {});
    const orientation = mode === 'landscape'
      ? window.Orientation.AUTO_ROTATION_LANDSCAPE_RESTRICTED
      : (mode === 'portrait' ? window.Orientation.PORTRAIT : window.Orientation.AUTO_ROTATION_RESTRICTED);
    const label = mode === 'landscape' ? '横屏' : (mode === 'portrait' ? '竖屏' : '自动旋转');
    window.getLastWindow(this.context).then((win: window.Window) => {
      return win.setPreferredOrientation(orientation);
    }).then(() => {
      ToastQueue.show({ message: `屏幕方向 · ${label}`, duration: 1500 });
    }).catch((err: Error) => {
      Logger.warn('StreamPage', `切换屏幕方向失败: ${err.message}`);
    });
  }

  private clearStickyModifiers(): void {
    this.stickyCtrl = false;
    this.stickyAlt = false;
    this.stickyShift = false;
    this.stickyWin = false;
  }

  private sendKeysWithStickyModifiers(baseKeys: number[]): void {
    const merged: number[] = [];
    if (this.stickyCtrl && !baseKeys.includes(VirtualKey.VK_CONTROL)) {
      merged.push(VirtualKey.VK_CONTROL);
    }
    if (this.stickyAlt && !baseKeys.includes(VirtualKey.VK_MENU)) {
      merged.push(VirtualKey.VK_MENU);
    }
    if (this.stickyShift && !baseKeys.includes(0x10)) {
      merged.push(0x10);
    }
    if (this.stickyWin && !baseKeys.includes(VirtualKey.VK_LWIN)) {
      merged.push(VirtualKey.VK_LWIN);
    }
    for (let i = 0; i < baseKeys.length; i++) {
      merged.push(baseKeys[i]);
    }
    if (merged.length > 0) {
      this.viewModel.getSession()?.sendKeys(merged);
    }
    if (this.stickyCtrl || this.stickyAlt || this.stickyShift || this.stickyWin) {
      this.clearStickyModifiers();
    }
  }

  private async loadCustomBottomShortcuts(): Promise<void> {
    try {
      const raw = await PreferencesUtil.get<string>(BOTTOM_SHORTCUT_BAR_CUSTOM_PREF_KEY, '');
      if (!raw || raw.trim().length === 0) {
        this.customBottomShortcuts = [];
        return;
      }
      const parsed = JSON.parse(raw) as CustomBottomShortcut[];
      if (Array.isArray(parsed)) {
        this.customBottomShortcuts = parsed.filter(
          (item: CustomBottomShortcut) => item && typeof item.label === 'string' && Array.isArray(item.keys) && item.keys.length > 0
        );
      }
    } catch (_e) {
      this.customBottomShortcuts = [];
    }
  }

  private saveCustomBottomShortcuts(): void {
    PreferencesUtil.put(BOTTOM_SHORTCUT_BAR_CUSTOM_PREF_KEY, JSON.stringify(this.customBottomShortcuts)).catch(() => {});
  }

  private openAddBottomShortcutDialog(): void {
    this.bottomBarShortcutDialogController = new CustomDialogController({
      builder: BottomBarShortcutDialog({
        onAdd: (item: CustomBottomShortcut) => {
          this.customBottomShortcuts = [...this.customBottomShortcuts, item];
          this.saveCustomBottomShortcuts();
          ToastQueue.show({ message: `已添加快捷键「${item.label}」`, duration: 1500 });
        },
        onDismiss: () => {
          this.bottomBarShortcutDialogController = null;
          this.requestStreamFocus();
        }
      }),
      autoCancel: true,
      customStyle: true,
      alignment: DialogAlignment.Center
    });
    this.bottomBarShortcutDialogController.open();
  }

  private deleteCustomBottomShortcut(id: string): void {
    const target = this.customBottomShortcuts.find((it: CustomBottomShortcut) => it.id === id);
    this.customBottomShortcuts = this.customBottomShortcuts.filter((it: CustomBottomShortcut) => it.id !== id);
    this.saveCustomBottomShortcuts();
    if (target) {
      ToastQueue.show({ message: `已删除自定义快捷键「${target.label}」`, duration: 1500 });
    }
  }

  private async loadGamepadLayout(): Promise<void> {
    try {
      const raw = await PreferencesUtil.get<string>(GAMEPAD_LAYOUT_PREF_KEY, '');
      if (!raw || raw.trim().length === 0) {
        this.gamepadOffsetX = 0;
        this.gamepadOffsetY = 0;
        return;
      }
      const parsed = JSON.parse(raw) as VirtualGamepadLayoutConfig;
      this.gamepadOffsetX = typeof parsed?.offsetX === 'number' && Number.isFinite(parsed.offsetX) ? parsed.offsetX : 0;
      this.gamepadOffsetY = typeof parsed?.offsetY === 'number' && Number.isFinite(parsed.offsetY) ? parsed.offsetY : 0;
      this.clampGamepadOffsetsForContainer();
    } catch (_e) {
      this.gamepadOffsetX = 0;
      this.gamepadOffsetY = 0;
    }
  }

  private async saveGamepadLayout(): Promise<boolean> {
    const payload: VirtualGamepadLayoutConfig = {
      offsetX: Math.round(this.gamepadOffsetX),
      offsetY: Math.round(this.gamepadOffsetY)
    };
    try {
      await PreferencesUtil.put(GAMEPAD_LAYOUT_PREF_KEY, JSON.stringify(payload));
      return true;
    } catch (err) {
      Logger.warn('StreamPage', `[StreamPage] saveGamepadLayout failed: ${(err as Error).message}`);
      return false;
    }
  }

  private async resetGamepadLayout(): Promise<void> {
    this.gamepadOffsetX = 0;
    this.gamepadOffsetY = 0;
    this.controllerScaleValue = 1.0;
    this.controllerOpacityValue = 0.75;
    this.controllerMirrorX = false;
    PreferencesUtil.put('piulink.controller.mirrorX', false).catch(() => {});
    VirtualControlPresetStore.setActiveId('gamepad', 'builtin_gamepad_0').catch(() => {});
    VirtualControllerOverlay.saveScale(1.0);
    VirtualControllerOverlay.saveOpacity(0.75);
    PreferencesUtil.put(SettingsKeys.OSC_OPACITY, Math.round(0.75 * 100)).catch(() => {});
    const saved = await this.saveGamepadLayout();
    ToastQueue.show({
      message: saved ? '虚拟手柄位置与外观已重置' : '虚拟手柄布局保存失败，请重试',
      duration: 1600
    });
  }

  private clampGamepadOffsetsForContainer(): void {
    const maxX = this.streamContainerWidthVp > 0 ? Math.min(220, Math.round(this.streamContainerWidthVp * 0.25)) : 160;
    const maxY = this.streamContainerHeightVp > 0 ? Math.min(220, Math.round(this.streamContainerHeightVp * 0.3)) : 160;
    if (this.gamepadOffsetX < -maxX) this.gamepadOffsetX = -maxX;
    if (this.gamepadOffsetX > maxX) this.gamepadOffsetX = maxX;
    if (this.gamepadOffsetY < -maxY) this.gamepadOffsetY = -maxY;
    if (this.gamepadOffsetY > maxY) this.gamepadOffsetY = maxY;
  }

  private clampLeftFloatingBallOffsetForContainer(): void {
    const containerH = this.streamContainerHeightVp > 0
      ? this.streamContainerHeightVp
      : this.viewModel.displayInfo.screenHeight;
    if (containerH <= 0) {
      return;
    }
    const halfSpan = (containerH - 42) / 2;
    const minOffset = -Math.max(0, halfSpan - 12);
    const maxOffset = Math.max(0, halfSpan - 12 - this.bottomSafeHeight);
    const clamped = Math.max(minOffset, Math.min(maxOffset, this.leftFloatingBallOffsetY));
    if (clamped !== this.leftFloatingBallOffsetY) {
      this.leftFloatingBallOffsetY = clamped;
    }
  }

  private getGamepadBottomClearanceVp(): number {
    const barClearance = (this.showBottomShortcutBar && !this.bottomBarCollapsed)
      ? (52 + Math.max(0, this.bottomBarOffsetY))
      : 0;
    return barClearance + Math.max(0, this.bottomSafeHeight);
  }

  private openInStreamTransferDialog(): void {
    const target = this.getCompanionTarget();
    if (!target) {
      ToastQueue.show({ message: '当前会话缺少主机连接信息，无法打开文件传输', duration: 2000 });
      return;
    }
    const computerName = ComputerManager.getInstance().getComputer(this.computerId)?.name || target.host;
    const tunnelFilePort = ComputerManager.getInstance().getP2pFileTransferPort(this.computerId);
    this.inStreamTransferController = new CustomDialogController({
      builder: InStreamTransferDialog({
        host: target.host,
        companionPort: target.companionPort,
        tunnelFilePort: tunnelFilePort,
        computerName: computerName,
        serverCert: target.serverCert,
        onDismiss: () => {
          this.inStreamTransferController = null;
          this.requestStreamFocus();
        }
      }),
      autoCancel: true,
      customStyle: true,
      alignment: DialogAlignment.Center
    });
    this.inStreamTransferController.open();
  }

  private getRightDockActiveActions(): string[] {
    const active: string[] = [];
    if (this.gameLookMode) active.push('game_look');
    if (this.showVirtualWasd) active.push('virtual_wasd');
    if (this.wasdEditMode) active.push('edit_controls');
    if (this.showBottomShortcutBar) active.push('shortcut_bar');
    if (this.showCustomKeys) active.push('custom_keys');
    return active;
  }

  private setGameLookMode(enabled: boolean, notify: boolean): void {
    if (this.gameLookMode === enabled) return;
    this.resetGameLookTouch();
    this.touchInputHandler.cancelActiveInput();
    this.gameLookMode = enabled;
    if (enabled) {
      this.savedLocalCursorBeforeGameLook = this.viewModel.showLocalCursor;
      this.viewModel.showLocalCursor = false;
      if (notify) {
        ToastQueue.show({ message: '游戏视角模式已开启：滑动画面旋转 3D 视角', duration: 2000 });
      }
    } else {
      this.viewModel.showLocalCursor = this.savedLocalCursorBeforeGameLook;
      if (notify) {
        ToastQueue.show({ message: '游戏视角模式已关闭', duration: 1500 });
      }
    }
  }

  private resetGameLookTouch(): void {
    this.gameLookPointerId = -1;
    this.gameLookAccumX = 0;
    this.gameLookAccumY = 0;
  }

  /**
   * 3D 游戏视角模式：仅发送平滑相对鼠标增量（sendMouseMove），
   * 完全抑制本地光标干扰与误触点击。
   */
  private handleGameLookTouch(event: TouchEvent): boolean {
    if (!this.gameLookMode || !this.viewModel.isConnected) return false;
    if (event.touches && event.touches.length >= 3) {
      this.resetGameLookTouch();
      return false;
    }
    if (this.menuMouseSuspended || this.hotkeyHelpVisible || !this.streamWindowFocused || this.wasdEditMode) {
      this.resetGameLookTouch();
      return true;
    }
    const changed = event.changedTouches;
    if (!changed || changed.length === 0) return true;

    if (event.type === TouchType.Down && this.gameLookPointerId === -1) {
      const t = changed[0];
      this.gameLookPointerId = t.id;
      this.gameLookLastX = t.windowX;
      this.gameLookLastY = t.windowY;
      this.gameLookAccumX = 0;
      this.gameLookAccumY = 0;
      return true;
    }

    if (event.type === TouchType.Move) {
      const active = changed.find((t) => t.id === this.gameLookPointerId);
      if (active) {
        const rawDx = active.windowX - this.gameLookLastX;
        const rawDy = active.windowY - this.gameLookLastY;
        this.gameLookLastX = active.windowX;
        this.gameLookLastY = active.windowY;
        const sensitivity = this.gameLookSensitivity * Math.max(0.5, this.touchpadSensitivity / 1.5);
        this.gameLookAccumX += rawDx * sensitivity;
        this.gameLookAccumY += rawDy * sensitivity;
        const sendDx = Math.trunc(this.gameLookAccumX);
        const sendDy = Math.trunc(this.gameLookAccumY);
        if (sendDx !== 0 || sendDy !== 0) {
          this.gameLookAccumX -= sendDx;
          this.gameLookAccumY -= sendDy;
          MoonBridge.sendMouseMove(sendDx, sendDy);
        }
      }
      return true;
    }

    if (event.type === TouchType.Up || event.type === TouchType.Cancel) {
      const ended = changed.find((t) => t.id === this.gameLookPointerId);
      if (ended || event.type === TouchType.Cancel) {
        this.resetGameLookTouch();
      }
      return true;
    }

    return true;
  }

  private sendWasdKey(vk: number, isDown: boolean): void {
    const session = this.viewModel.getSession();
    if (session) {
      session.sendKeyboardInput(vk, isDown ? 0x03 : 0x04);
    }
  }

  private async applyKeysPreset(presetId: string): Promise<void> {
    const records = await VirtualControlPresetStore.list('keys');
    const target = records.find((r) => r.id === presetId);
    if (!target) return;
    const parsed = parseKeysPresetData(target.data);
    if (!parsed) return;

    // Keep the user's current layout intact when they try a built-in preset.
    const buttons: CustomKeyDef[] = [];
    for (const source of parsed.buttons) {
      const key = createDefaultKeyDef();
      key.label = source.label;
      key.xPercent = source.xRatio;
      key.yPercent = source.yRatio;
      key.width = source.sizeVp;
      key.height = source.sizeVp;
      if (source.mouseButton !== undefined && source.mouseButton >= 1 && source.mouseButton <= 5) {
        key.action = { type: 'mouse', button: source.mouseButton } as MouseButtonAction;
      } else if (source.vk !== undefined && source.vk > 0 && source.vk <= 255) {
        key.action = { type: 'keyboard', vk: source.vk } as KeyboardAction;
      } else {
        continue;
      }
      buttons.push(key);
    }
    if (buttons.length > 0) {
      const profileName = 'PiuLink · ' + target.name;
      if (!(await CustomKeyStore.switchProfile(profileName))) {
        if (!(await CustomKeyStore.createProfile(profileName))) {
          ToastQueue.show({ message: '无法保存按键预设', duration: 1800 });
          return;
        }
        await CustomKeyStore.saveKeys(buttons);
      }
      this.customKeyEditMode = false;
      this.customKeyProfileVersion++;
      this.setCustomKeysVisible(true);
    }
    this.showVirtualWasd = parsed.wasdEnabled;
    PreferencesUtil.put('piulink.virtualWasd.visible', parsed.wasdEnabled).catch(() => {});
    this.cameraLookZoneConfig = parsed.cameraLookZone;
    this.showCameraLookZone = true;
    saveCameraLookZoneConfig(parsed.cameraLookZone).catch(() => {});
    PreferencesUtil.put(CAMERA_LOOK_ZONE_VISIBLE_PREF_KEY, true).catch(() => {});
    await VirtualControlPresetStore.setActiveId('keys', target.id);
    ToastQueue.show({
      message: `已应用「${target.name}」· ${cameraLookModeLabel(parsed.cameraLookZone.mode)}`,
      duration: 2000
    });
  }

  private openRightDockEditor(): void {
    this.touchInputHandler.cancelActiveInput();
    this.resetGameLookTouch();
    this.rightDockEditorOpen = true;
    const handleDismiss = (): void => {
      if (!this.rightDockEditorOpen && this.rightDockEditorController === null) {
        return;
      }
      this.rightDockEditorOpen = false;
      this.rightDockEditorController = null;
      this.requestStreamFocus();
    };
    this.rightDockEditorController = new CustomDialogController({
      builder: RightQuickDockEditorDialog({
        initialItems: this.rightDockItems,
        onSave: (items: RightDockItem[]): void => {
          this.rightDockItems = items;
          saveRightDockItems(items).catch((err: Error) => {
            Logger.warn('StreamPage', `Failed to save right dock items: ${err?.message ?? err}`);
            ToastQueue.show({ message: '保存右侧快捷坞失败', duration: 1800 });
          });
        },
        onDismiss: (): void => {
          handleDismiss();
        }
      }),
      alignment: DialogAlignment.Center,
      customStyle: true,
      backgroundColor: Color.Transparent,
      onWillDismiss: (action: DismissDialogAction): void => {
        action.dismiss();
        handleDismiss();
      }
    });
    this.rightDockEditorController.open();
  }

  showStreamMenu(): void {
    if (!this.menuManager) return;

    // 暂停鼠标全速轮询（Monitor 暂停 + DisplaySync 停止）
    this.menuMouseSuspended = true;
    this.inputHandler.stopMouseInterceptor();
    this.stopMouseKeepAlive();
    
    this.gameMenuDialogController = new CustomDialogController({
      builder: GameMenuDialog({
        viewModel: this.viewModel,
        superCmds: this.cmdList,
        isUsbDriverMode: !this.gamepadManager.isUsingGameControllerKit(),
        hasUsbGamepad: this.gamepadManager.hasUsbGamepad(),
        isMouseEmulationActive: this.gamepadManager.isMouseEmulationActive(),
        hasConnectedGamepad: this.gamepadManager.getConnectedGamepads().length > 0,
        isFullscreen: this.windowManager?.isFullscreen ?? true,
        controllerOpacity: this.controllerOpacityValue,
        controllerScale: this.controllerScaleValue,
        touchPassthrough: this.touchPassthrough,
        showCustomKeys: this.showCustomKeys,
        isPanZoomActive: this.isTouchOverrideEnabled,
        keyInterceptorAvailable: InputInterceptorService.getInstance().isInjectApiAvailable(),
        keyInterceptorEnabled: InputInterceptorService.getInstance().isActive(),
        hostScreenOff: this.hostScreenOff,
        lockOnDisconnect: this.lockOnDisconnect,
        superScreenActive: this.superScreenActive,
        initialDisplays: this.cachedDisplays,
        touchpadSensitivity: this.touchpadSensitivity,
        cursorScale: this.cursorScalePercent,
        networkWarningsEnabled: !this.disableWarnings,
        backgroundTaskEnabled: this.enableBackgroundTask,
        autoPipEnabled: this.autoPipEnabled,
        hasAutoUnlockCredential: this.hasAutoUnlockCredential,
        hostDisplayTitle: this.appName || ComputerManager.getInstance().getComputer(this.computerId)?.name || '',
        gameLookMode: this.gameLookMode,
        showVirtualWasd: this.showVirtualWasd,
        showCameraLookZone: this.showCameraLookZone,
        cameraLookZoneMode: this.cameraLookZoneConfig.mode,
        showBottomShortcutBar: this.showBottomShortcutBar,
        floatingHandleAutoDim: this.floatingHandleAutoDim,
        hideLeftFloatingBall: this.hideLeftFloatingBall,
        hideRightQuickDock: this.hideRightQuickDock,
        screenOrientationMode: this.screenOrientationMode,
        callbacks: this.buildGameMenuCallbacks()
      }),
      alignment: DialogAlignment.CenterEnd,
      customStyle: true,
      backgroundColor: Color.Transparent,
      onWillDismiss: (action: DismissDialogAction): void => {
        action.dismiss();
        this.handleGameMenuDismissed();
      },
      // 弹窗真正从组件树移除后才把键盘焦点拉回串流画面
      onDidDisappear: (): void => {
        this.requestStreamFocus();
      }
    });
    this.gameMenuDialogController.open();
  }
  
  /**
   * 获取 XComponent 实际渲染宽度（vp）
   * 解析 Length 类型（'100%' 或数字）为实际 vp 值
   */
  private getXComponentWidthVp(): number {
    if (typeof this.xComponentWidth === 'string') {
      // '100%' 模式 — 优先使用 onAreaChange 缓存的实际尺寸
      return this.xComponentActualWidthVp > 0
        ? this.xComponentActualWidthVp
        : this.viewModel.displayInfo.screenWidth;
    }
    return this.xComponentWidth as number;
  }

  /**
   * 获取 XComponent 实际渲染高度（vp）
   */
  private getXComponentHeightVp(): number {
    if (typeof this.xComponentHeight === 'string') {
      return this.xComponentActualHeightVp > 0
        ? this.xComponentActualHeightVp
        : this.viewModel.displayInfo.screenHeight;
    }
    return this.xComponentHeight as number;
  }

  /**
   * 根据位置名称获取 ArkUI Alignment 枚举
   */
  private getAlignmentFromPosition(position: string): Alignment {
    switch (position) {
      case '左上': return Alignment.TopStart;
      case '上': return Alignment.Top;
      case '右上': return Alignment.TopEnd;
      case '左': return Alignment.Start;
      case '居中': return Alignment.Center;
      case '右': return Alignment.End;
      case '左下': return Alignment.BottomStart;
      case '下': return Alignment.Bottom;
      case '右下': return Alignment.BottomEnd;
      default: return Alignment.Center;
    }
  }

  /**
   * 更新画面位置和偏移（从 displayInfo 中读取设置）
   */
  private updateDisplayPosition(): void {
    this.xComponentAlignment = this.getAlignmentFromPosition(
      this.viewModel.displayInfo.screenPosition
    );
    // 将百分比偏移转换为 vp（基于 XComponent 实际尺寸）
    const baseWidth = this.getXComponentWidthVp();
    const baseHeight = this.getXComponentHeightVp();
    this.xComponentOffsetX = baseWidth * this.viewModel.displayInfo.screenOffsetX / 100;
    const configuredOffsetY = baseHeight * this.viewModel.displayInfo.screenOffsetY / 100;
    this.xComponentOffsetY = this.computeKeyboardAdjustedOffsetY(configuredOffsetY, baseHeight);
  }

  private computeKeyboardAdjustedOffsetY(configuredOffsetY: number, baseHeight: number): number {
    if (!this.showKeyboardPanel || this.keyboardHeight <= 0 || baseHeight <= 0) {
      return configuredOffsetY;
    }
    const maxShift = Math.min(this.keyboardHeight * 0.5, baseHeight * 0.45);
    return configuredOffsetY - Math.max(0, maxShift);
  }

  private updateKeyboardViewportOffset(): void {
    const baseHeight = this.getXComponentHeightVp();
    const configuredOffsetY = baseHeight * this.viewModel.displayInfo.screenOffsetY / 100;
    this.xComponentOffsetY = this.computeKeyboardAdjustedOffsetY(configuredOffsetY, baseHeight);
  }

  /**
   * 重新计算 XComponent 尺寸（窗口模式切换/窗口大小变化后调用）
   */
  private async recalculateXComponentSize(): Promise<void> {
    if (!this.windowManager) return;

    const measuredViewport = this.getMeasuredVideoViewportSize();
    if (this.windowManager.isFullscreen && !measuredViewport) {
      // 全屏：按屏幕尺寸精确计算 letterbox/pillarbox
      const screenSize = await this.windowManager.updateScreenSize();
      this.viewModel.displayInfo.screenWidth = screenSize.width;
      this.viewModel.displayInfo.screenHeight = screenSize.height;
      this.panZoomHandler.setParentSize(screenSize.width, screenSize.height);
      const size = this.windowManager.calculateXComponentSize(
        this.viewModel.displayInfo.stretchVideo
      );
      this.xComponentWidth = size.width;
      this.xComponentHeight = size.height;
    } else {
      // 窗口/浮窗/画中画：按实际 ArkUI 内容区等比适配，避免 Surface 被父容器裁剪
      const viewportSize = measuredViewport ? measuredViewport :
        await this.windowManager.getCurrentWindowViewportSize();
      const size = this.windowManager.calculateXComponentSizeForViewport(
        viewportSize.width,
        viewportSize.height,
        this.viewModel.displayInfo.stretchVideo
      );
      this.viewModel.displayInfo.screenWidth = viewportSize.width;
      this.viewModel.displayInfo.screenHeight = viewportSize.height;
      this.panZoomHandler.setParentSize(viewportSize.width, viewportSize.height);
      this.xComponentWidth = size.width;
      this.xComponentHeight = size.height;
    }
    // 更新画面位置和偏移
    this.updateDisplayPosition();
  }

  private resetOrClampPanZoomForContainer(width: number, height: number): void {
    if (width <= 0 || height <= 0) return;
    this.panZoomHandler.setParentSize(width, height);
    if (this.videoScale <= 1.001) {
      if (this.videoScale !== 1.0 || this.videoTranslateX !== 0 || this.videoTranslateY !== 0) {
        this.panZoomHandler.reset();
        this.videoScale = 1.0;
        this.videoTranslateX = 0;
        this.videoTranslateY = 0;
      }
      return;
    }
    const maxTranslateX = Math.max(0, width * (this.videoScale - 1));
    const maxTranslateY = Math.max(0, height * (this.videoScale - 1));
    const clampedX = Math.max(-maxTranslateX, Math.min(0, this.videoTranslateX));
    const clampedY = Math.max(-maxTranslateY, Math.min(0, this.videoTranslateY));
    if (clampedX !== this.videoTranslateX || clampedY !== this.videoTranslateY) {
      this.panZoomHandler.setTranslation(clampedX, clampedY);
      this.videoTranslateX = clampedX;
      this.videoTranslateY = clampedY;
    }
  }

  private async handleVideoViewportAreaChange(width: number, height: number): Promise<void> {
    if (!this.windowManager) return;
    if (width <= 0 || height <= 0) return;
    if (Math.abs(this.videoViewportWidthVp - width) < 0.5 &&
      Math.abs(this.videoViewportHeightVp - height) < 0.5) {
      return;
    }

    const hadPrevViewport = this.videoViewportWidthVp > 0 && this.videoViewportHeightVp > 0;
    this.videoViewportWidthVp = width;
    this.videoViewportHeightVp = height;
    await this.recalculateXComponentSize();
    if (!this.pageDisposed && hadPrevViewport) {
      this.resetOrClampPanZoomForContainer(width, height);
    }
  }

  private getMeasuredVideoViewportSize(): DisplaySize | null {
    if (this.videoViewportWidthVp <= 0 || this.videoViewportHeightVp <= 0) {
      return null;
    }
    return {
      width: this.videoViewportWidthVp,
      height: this.videoViewportHeightVp
    };
  }

  /**
   * 恢复鼠标全速轮询（对话框关闭后调用）
   */
  private resumeMouseInterceptor(): void {
    if (!this.viewModel.isConnected || this.menuMouseSuspended || this.hotkeyHelpVisible) return;
    this.stopMouseKeepAlive();
    const monitorOk = this.inputHandler.startMouseInterceptor(
      this.getXComponentWidthVp(),
      this.getXComponentHeightVp(),
      this.windowManager?.windowId ?? -1,
      this.windowManager?.isFullscreen ?? false
    );
    if (!monitorOk) {
      this.startMouseKeepAlive();
    }
  }

  /**
   * 启动鼠标高帧率保持
   *
   * 使用 DisplaySync 直接向系统合成器请求高刷新率，
   * 保持 ArkUI 渲染循环高帧率，使 .onMouse 以屏幕刷新率投递。
   * 仅在 C++ Mouse Monitor 不可用时使用。
   */
  private startMouseKeepAlive(): void {
    // The stream fallback already keeps this UI pipeline requesting frames.
    if (this.pageDisposed || this.mouseDisplaySync || this.streamDisplaySync) return;
    try {
      const deviceRefreshRate = getDisplayRequestHz(Math.max(60, this.viewModel.streamConfig?.fps ?? 60));
      this.mouseDisplaySync = displaySync.create();
      this.mouseDisplaySync.setExpectedFrameRateRange({
        min: 0,
        max: deviceRefreshRate,
        expected: deviceRefreshRate,
      });
      this.mouseDisplaySync.on('frame', () => {});
      this.getUIContext().runScopedTask(() => { this.mouseDisplaySync?.start(); });
      Logger.info('StreamPage', `StreamPage: DisplaySync 已启动（期望 ${deviceRefreshRate}Hz）`);
    } catch (e) {
      Logger.warn('StreamPage', 'StreamPage: DisplaySync 创建失败:', JSON.stringify(e));
      if (this.mouseDisplaySync) {
        try { this.mouseDisplaySync.stop(); } catch (_) {}
        try { this.mouseDisplaySync.off('frame'); } catch (_) {}
        this.mouseDisplaySync = null;
      }
    }
  }

  /**
   * 停止鼠标高帧率保持
   */
  private stopMouseKeepAlive(): void {
    if (this.mouseDisplaySync) {
      try { this.mouseDisplaySync.stop(); } catch (_) {}
      try { this.mouseDisplaySync.off('frame'); } catch (_) {}
      this.mouseDisplaySync = null;
      Logger.info('StreamPage', 'StreamPage: DisplaySync 已停止');
    }
  }

  /**
   * 显示快捷键编辑器
   * @param editingShortcut 如果传入，则为编辑模式
   */
  showShortcutEditor(editingShortcut?: Shortcut): void {
    this.shortcutEditorController = new CustomDialogController({
      builder: ShortcutEditorDialog({
        editingShortcut: editingShortcut,
        callbacks: {
          onSave: async (data: ShortcutEditData) => {
            if (editingShortcut) {
              await this.shortcutManager.updateShortcut(
                editingShortcut.id,
                data.name,
                data.keys,
                data.icon,
                data.color,
                data.keySequence
              );
              ToastQueue.show({ message: `快捷键 "${data.name}" 已更新` });
            } else {
              await this.shortcutManager.addShortcut(data.name, data.keys, data.icon, data.color, data.keySequence);
              ToastQueue.show({ message: `快捷键 "${data.name}" 已添加` });
            }
            this.resumeMouseInterceptor();
          },
          onCancel: () => {
            this.resumeMouseInterceptor();
          }
        }
      }),
      alignment: DialogAlignment.Center,
      customStyle: true,
      backgroundColor: Color.Transparent
    });
    this.shortcutEditorController.open();
  }
  
  /**
   * 循环切换自定义按键配置（SpecialAction 触发）
   */
  async cycleCustomKeyProfile(): Promise<void> {
    this.customKeyManager?.reset();
    const profile = await CustomKeyStore.cycleNextProfile();
    if (profile) {
      this.customKeyProfileVersion++;
      // 保存按 hostUuid + appId 隔离的游戏→配置关联
      if (this.appId > 0) {
        PreferencesUtil.put(this.hostPrefKey(`customKeyProfile.${this.appId}`), profile.name).catch(() => {});
      }
      ToastQueue.show({ message: `已切换到: ${profile.name}`, duration: 1500 });
    } else {
      ToastQueue.show({ message: '仅有一个配置', duration: 1500 });
    }
  }

  /**
   * 显示触摸模式菜单 (保留用于其他地方调用)
   */
  showTouchModeMenu(): void {
    if (!this.menuManager) return;
    
    this.optionPickerDialogConfig = this.menuManager.getTouchModeMenuConfig();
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
  
  /**
   * 配置串流窗口（分辨率 → 窗口全屏 → 方向 → 屏幕尺寸 → XComponent 尺寸）
   * 初次连接和重连均需调用，避免遗漏步骤导致画面缩小/黑边
   */
  private async configureStreamWindow(): Promise<void> {
    // 设置串流分辨率
    this.windowManager?.setStreamResolution(
      this.viewModel.displayInfo.streamWidth,
      this.viewModel.displayInfo.streamHeight
    );

    // 确保窗口处于全屏沉浸模式
    await this.windowManager?.configureWindow();

    // 配置屏幕方向
    await this.windowManager?.configureOrientation();

    // 更新屏幕尺寸
    const screenSize = await this.windowManager?.updateScreenSize();
    const measuredViewport = this.getMeasuredVideoViewportSize();
    const viewportSize = measuredViewport ? measuredViewport : screenSize;
    if (viewportSize) {
      this.viewModel.displayInfo.screenWidth = viewportSize.width;
      this.viewModel.displayInfo.screenHeight = viewportSize.height;
      this.panZoomHandler.setParentSize(viewportSize.width, viewportSize.height);
    }

    // 计算 XComponent 尺寸（letterbox/pillarbox）
    const xComponentSize = measuredViewport
      ? this.windowManager?.calculateXComponentSizeForViewport(
        measuredViewport.width,
        measuredViewport.height,
        this.viewModel.displayInfo.stretchVideo
      )
      : this.windowManager?.calculateXComponentSize(this.viewModel.displayInfo.stretchVideo);
    if (xComponentSize) {
      this.xComponentWidth = xComponentSize.width;
      this.xComponentHeight = xComponentSize.height;
      Logger.info('StreamPage', `StreamPage: XComponent 尺寸 = ${JSON.stringify(xComponentSize)}`);
    }

    // 应用画面位置和偏移
    this.updateDisplayPosition();
  }

  /**
   * 超分辨率状态 Toast：启动后提示用户超分是否生效
   */
  private showUpscaleToast(): void {
    const config = this.viewModel.streamConfig;
    if (!config || config.upscaleMode === 0) return;

    try {
      const d = display.getDefaultDisplaySync();
      const screenW = d.width;
      const screenH = d.height;
      const streamW = config.width;
      const streamH = config.height;

      // 计算 XComponent 实际像素尺寸（保持视频宽高比的 letterbox 区域）
      const videoAspectRatio = streamW / streamH;
      const screenAspectRatio = screenW / screenH;
      let outW: number, outH: number;
      if (screenAspectRatio > videoAspectRatio) {
        outH = screenH;
        outW = Math.floor(outH * videoAspectRatio);
      } else {
        outW = screenW;
        outH = Math.floor(outW / videoAspectRatio);
      }

      const activeNames: Record<number, string> = { 1: 'XEngine', 2: 'FSR 1' };
      const activeMode = this.viewModel.activeUpscaleMode;
      const needsUpscale = (streamW < outW || streamH < outH);

      if (activeMode > 0 && needsUpscale) {
        // native 真正启用了超分引擎
        ToastQueue.show({
          message: `${activeNames[activeMode]} 超分已启用: ${streamW}×${streamH} → ${outW}×${outH}`,
          duration: 2500
        });
      } else if (!needsUpscale) {
        // 串流分辨率 >= 屏幕，无需超分
        ToastQueue.show({
          message: `超分辨率未生效: 串流 ${streamW}×${streamH} ≥ 屏幕 ${outW}×${outH}`,
          duration: 2500
        });
      } else {
        // 用户开启了超分但 native 未激活（扩展不可用 / 初始化失败 / 运行时熔断）
        ToastQueue.show({
          message: `超分辨率初始化失败，已自动关闭 (${streamW}×${streamH} → ${outW}×${outH})`,
          duration: 2500
        });
      }
    } catch (_) {}
  }

  /**
   * 是否有正在展示的交互弹层（此时不应把焦点抢回串流画面）。
   */
  private hasInteractiveOverlay(): boolean {
    return this.showVirtualKeyboard || this.showKeyboardPanel || this.customKeyEditMode ||
      this.wasdEditMode || this.cameraLookZoneEditMode || this.rightDockEditorOpen || this.rightDockEditorController !== null ||
      this.gameMenuDialogController !== null || this.showStreamReport || this.hotkeyHelpVisible;
  }

  /**
   * 把焦点拉回串流 NavDestination。
   *
   * StreamPage 迁移到 Navigation/NavDestination 后不再是 @Entry 路由页，
   * NavDestinationContent 在部分设备上不可获焦，向其子节点 Stack 请求焦点
   * 会抛出 150002（存在不可获焦祖先）。因此直接在 NavDestination 上接收
   * 物理键盘事件；未消费的 ESC 会被系统按默认行为当作"返回"。
   * 凡可能改变焦点的节点（串流(重)启动、窗口重新获焦、菜单/IME
   * 面板关闭）都需要显式复焦。
   * 仅在串流建立中/活跃且无交互弹层展示时执行（含延迟回调与重试路径），
   * 避免覆盖弹层焦点或在会话结束后抢焦；启动路径 isConnected 要等首帧
   * 解码才置位，故同时放行 isConnecting。组件尚未挂树时 requestFocus 抛
   * 150003，延迟重试一次。
   */
  private requestStreamFocus(retry: boolean = true): void {
    if (this.pageDisposed || this.hasInteractiveOverlay() ||
      (!this.viewModel.isConnected && !this.viewModel.isConnecting)) return;
    try {
      this.getUIContext().getFocusController().requestFocus(STREAM_FOCUS_KEY);
      Logger.info('StreamPage', 'StreamPage: 串流键盘焦点已请求 (streamNavDestination)');
    } catch (e) {
      Logger.warn('StreamPage', `StreamPage: 请求串流焦点失败: ${JSON.stringify(e)}`);
      if (retry) {
        this.scheduleManagedTimeout(() => this.requestStreamFocus(false), 300);
      }
    }
  }

  /**
   * 设置 XComponent 帧率 + 获取 surfaceId + 启动串流
   */
  private async launchStream(): Promise<void> {
    // 页面已销毁时（异步启动链路在 aboutToDisappear 后恢复）放弃启动，
    // 避免对已销毁页面重新产生高刷请求
    if (this.pageDisposed) {
      Logger.warn('StreamPage', 'launchStream: 页面已销毁，跳过串流启动');
      return;
    }

    // Reconnects reuse this page; release the previous request before any new attempt.
    this.resetStreamFrameHints();
    const surfaceId = this.xComponentController.getXComponentSurfaceId();

    const requestedFps = this.viewModel.streamConfig?.fps ?? 60;
    const requestedWidth = this.viewModel.displayInfo.streamWidth;
    const requestedHeight = this.viewModel.displayInfo.streamHeight;
    this.configureStreamFrameHints();

    await this.viewModel.startStreaming(this.computerId, this.appId, surfaceId, this.context, this.displayGuid, this.useVdd);
    // Startup may finish after the page has already released its frame-rate resources.
    if (this.pageDisposed || this.viewModel.isStopping || this.streamExiting) return;
    const preparedId = (this.viewModel.getSession()?.getPreparedRequestId() ?? '').trim();
    if (preparedId.length > 0 && StreamPage.UUID_REGEX.test(preparedId)) {
      this.preparedRequestId = preparedId;
    }
    if ((this.viewModel.streamConfig?.fps ?? 60) !== requestedFps) {
      this.resetStreamFrameHints();
      this.configureStreamFrameHints();
    }
    if (this.viewModel.displayInfo.streamWidth !== requestedWidth ||
      this.viewModel.displayInfo.streamHeight !== requestedHeight) {
      await this.configureStreamWindow();
      if (this.pageDisposed || this.viewModel.isStopping || this.streamExiting) return;
    }

    // 将区域 DS5 触控板绑定到本次会话的 controller slot 0。
    this.touchInputHandler.setDs5TouchpadSink(this.viewModel.getSession());
    this.touchInputHandler.setDs5TouchpadFeedbackCallback((feedback: Ds5TouchpadFeedback): void => {
      this.handleDs5TouchpadFeedback(feedback);
    });
    this.touchInputHandler.setDs5TouchpadUnsupportedCallback(() => {
      if (this.viewModel.touchMode !== TouchMode.DS5_TOUCHPAD_ZONE) return;
      this.scheduleManagedTimeout(() => {
        if (this.viewModel.touchMode !== TouchMode.DS5_TOUCHPAD_ZONE) return;
        this.setTouchMode(TouchMode.TRACKPAD);
        ToastQueue.show({ message: '主机未启用 DS5 触控板协议，已回退为普通触控板', duration: 2500 });
      }, 0);
    });

    if (this.viewModel.touchMode === TouchMode.DS5_TOUCHPAD_ZONE &&
      !this.viewModel.isDs5TouchpadSupported()) {
      this.setTouchMode(TouchMode.TRACKPAD);
      ToastQueue.show({ message: '主机未启用 DS5 触控板协议，已回退为普通触控板', duration: 2500 });
    }

    // 串流启动后调度未识别 USB 手柄检测（延迟内 GCK 完成扫描）
    this.scheduleUnhandledUsbDetection();

    // 会话就绪后把键盘焦点拉回本页（NavDestination 不会自动获焦）
    this.requestStreamFocus();
  }

  private configureStreamFrameHints(): void {
    const streamConfig = this.viewModel.streamConfig;
    if (!streamConfig || streamConfig.fps <= 60) return;
    const displayHz = getDisplayRequestHz(streamConfig.fps);
    try {
      const frameNode = this.getUIContext().getFrameNodeById('streamSurface');
      this.xComponentFrameRequestActive = frameNode !== null && frameNode !== undefined &&
        MoonBridge.setXComponentFrameRate(frameNode, displayHz);
    } catch (e) {
      Logger.warn('StreamPage', `XComponent 帧率请求不可用: ${e}`);
    }
    if (!this.xComponentFrameRequestActive && displayHz > 60) {
      this.startStreamDisplaySync(displayHz);
    }
    try {
      MoonBridge.setFrameRateKeepAlive(true, displayHz);
    } catch (e) {
      Logger.warn('StreamPage', `启用帧率请求失败: ${e}`);
    }
    this.startStreamFrameDiagnostics(displayHz);
  }

  private confirmingPeer: boolean = false;

  private async confirmStreamPeer(): Promise<boolean> {
    if (this.confirmingPeer || this.pageDisposed || this.streamExiting) return false;
    this.confirmingPeer = true;
    try {
      const computer = ComputerManager.getInstance().getComputer(this.computerId);
      if (!computer) return false;
      const result = await this.getUIContext().getPromptAction().showDialog({
        title: '核对本次连接',
        message: `${computer.name}\n设备标识  ${computer.uuid}\n\n反诈骗提醒：请核对目标电脑。有人以退款、贷款或办案为由要求远程操作时，请取消连接。`,
        buttons: [{ text: '取消', color: '#666666' }, { text: '连接此电脑', color: '#1F8AFF' }]
      });
      if (result.index === 1) return !this.pageDisposed && !this.streamExiting;
    } catch {
      // Closing the dialog also cancels this connection.
    } finally {
      this.confirmingPeer = false;
    }
    if (!this.pageDisposed && !this.streamExiting) await this.exitStreamAndReturn();
    return false;
  }

  async startStreaming(): Promise<void> {
    if (this.streamStarting || this.viewModel.isConnected || this.viewModel.isConnecting ||
      this.pageDisposed || this.streamExiting) {
      Logger.warn('StreamPage', 'startStreaming: 正在启动/已连接或页面已退出，忽略重复调用');
      return;
    }
    this.streamStarting = true;
    try {
      if (!await this.confirmStreamPeer()) return;
      // 加载设置
      if (!(await this.viewModel.loadSettings())) return;
      if (this.pageDisposed || this.streamExiting || this.viewModel.isStopping) return;
      const savedDs5Zone = await PreferencesUtil.get<string>(
        SettingsKeys.DS5_TOUCHPAD_ZONE_RECT,
        TouchpadZoneGeometry.DEFAULT_ZONE_RECT
      );
      const parsedDs5Zone = TouchpadZoneGeometry.parseZoneRect(savedDs5Zone);
      this.ds5TouchpadZoneRect = TouchpadZoneGeometry.formatZoneRect(parsedDs5Zone);
      this.touchInputHandler.setDs5TouchpadZone(parsedDs5Zone);
      this.endStreamReportEnabled = await PreferencesUtil.get<boolean>(SettingsKeys.LATENCY_TOAST, false);
      this.lifecycleManager.setLatencyToastEnabled(this.endStreamReportEnabled);
      this.disableWarnings = await PreferencesUtil.get<boolean>(SettingsKeys.DISABLE_WARNINGS, false);
      this.lifecycleManager.setDisableWarnings(this.disableWarnings);
      this.enableBackgroundTask = await PreferencesUtil.get<boolean>(SettingsKeys.ENABLE_BACKGROUND_TASK, true);
      this.lifecycleManager.setEnableBackgroundTask(this.enableBackgroundTask);
      const globalAutoPip = await PreferencesUtil.get<boolean>('piulink.autoPip', false);
      this.autoPipEnabled = await PreferencesUtil.get<boolean>(this.hostPrefKey('autoPip'), globalAutoPip);
      const globalSensitivity = await PreferencesUtil.get<number>('piulink.touchpadSensitivity', 1.5);
      this.touchpadSensitivity = await PreferencesUtil.get<number>(this.hostPrefKey('touchpadSensitivity'), globalSensitivity);
      this.touchInputHandler.setSensitivity(this.touchpadSensitivity);
      this.viewModel.showLocalCursor = await PreferencesUtil.get<boolean>(
        this.hostPrefKey('showLocalCursor'),
        this.viewModel.showLocalCursor
      );
      const globalCursorScale = await PreferencesUtil.get<number>(CURSOR_SCALE_PREF_KEY, 100);
      const savedCursorScale = await PreferencesUtil.get<number>(
        this.hostPrefKey('cursorScalePercent'),
        globalCursorScale
      );
      this.cursorScalePercent = this.clampCursorScale(savedCursorScale);
      this.useVirtualKeyboard = await PreferencesUtil.get<boolean>(SettingsKeys.ENABLE_ONSCREEN_KEYBOARD, false);
      this.controllerScaleValue = await VirtualControllerOverlay.loadScale();
      const oldOpacity = await VirtualControllerOverlay.loadOpacity();
      const savedOpacity = await PreferencesUtil.get<number>(SettingsKeys.OSC_OPACITY, Math.round(oldOpacity * 100));
      this.controllerOpacityValue = Math.max(0.1, Math.min(1, savedOpacity / 100));
      this.controllerMirrorX = await PreferencesUtil.get<boolean>('piulink.controller.mirrorX', false);
      await this.gamepadManager.reloadSettings();

      // 配置 ESC 菜单按键（可替换为 F1/F12/~ 等）
      const escMenuKey = await PreferencesUtil.get<string>(SettingsKeys.ESC_MENU_KEY, 'ESC');
      this.inputHandler.setMenuKey(escMenuKey);
      const enableEscMenu = await PreferencesUtil.get<boolean>(SettingsKeys.ENABLE_ESC_MENU, true);
      this.inputHandler.setEscMenuEnabled(enableEscMenu);

      // 初始化自定义按键存储
      await this.customKeyManager?.init();
      this.rightDockItems = await loadRightDockItems();
      this.wasdConfig = await loadVirtualWasdConfig();
      this.showVirtualWasd = await PreferencesUtil.get<boolean>('piulink.virtualWasd.visible', false);
      this.cameraLookZoneConfig = await loadCameraLookZoneConfig();
      this.showCameraLookZone = await PreferencesUtil.get<boolean>(CAMERA_LOOK_ZONE_VISIBLE_PREF_KEY, false);
      this.showCustomKeys = await PreferencesUtil.get<boolean>('piulink.customKeys.visible', false);
      this.showBottomShortcutBar = await PreferencesUtil.get<boolean>(BOTTOM_SHORTCUT_BAR_PREF_KEY, false);
      this.bottomBarOffsetY = await PreferencesUtil.get<number>(BOTTOM_SHORTCUT_BAR_OFFSET_Y_PREF_KEY, 0);
      await this.loadCustomBottomShortcuts();
      this.floatingHandleAutoDim = await PreferencesUtil.get<boolean>(FLOATING_HANDLE_AUTO_DIM_PREF_KEY, true);
      this.hideLeftFloatingBall = await PreferencesUtil.get<boolean>(FLOATING_HANDLE_HIDE_LEFT_PREF_KEY, false);
      this.hideRightQuickDock = await PreferencesUtil.get<boolean>(FLOATING_HANDLE_HIDE_RIGHT_PREF_KEY, false);
      this.leftFloatingBallOffsetY = await PreferencesUtil.get<number>(FLOATING_HANDLE_LEFT_OFFSET_Y_PREF_KEY, 0);
      this.clampLeftFloatingBallOffsetForContainer();
      const savedOri = await PreferencesUtil.get<string>(STREAM_ORIENTATION_MODE_PREF_KEY, 'auto');
      this.screenOrientationMode = (savedOri === 'landscape' || savedOri === 'portrait') ? savedOri : 'auto';
      await this.loadGamepadLayout();
      this.resetFloatingHandleIdleTimer();
      if (this.pageDisposed || this.streamExiting || this.viewModel.isStopping) return;

      // 配置窗口（分辨率→全屏→方向→屏幕尺寸→XComponent 尺寸）
      await this.configureStreamWindow();
      if (this.pageDisposed || this.streamExiting || this.viewModel.isStopping) return;

      // 设置 HDR 高亮度（如果启用）
      const streamConfig = this.viewModel.streamConfig;
      if (streamConfig) {
        await this.windowManager?.setHdrBrightness(streamConfig.hdr, streamConfig.hdrHighBrightness);
        if (this.pageDisposed || this.streamExiting || this.viewModel.isStopping) return;
        // AIHDR 模式 (sdrToHdrMode===2)：启用系统 AI HDR 修饰器
        if (streamConfig.sdrToHdrMode === 2 && isAihdrSupported()) {
          const m = new AihdrModifier();
          m.enabled = true;
          m.brightness = this.aihdrModifier.brightness;
          this.aihdrModifier = m;
        }
      }
      
      // 设置触摸输入模式
      this.touchInputHandler.setMode(this.toTouchInputMode(this.viewModel.touchMode));
      // 配置双击时间阈值和双击拖动
      if (streamConfig) {
        this.touchInputHandler.setDoubleTapTimeThreshold(streamConfig.doubleTapTimeThreshold);
        this.touchInputHandler.setEnableDoubleClickDrag(streamConfig.enableDoubleClickDrag);
        this.touchInputHandler.setLowLatencyTouch(streamConfig.lowLatencyTouch);
      }
      
      // 设置连接终止回调
      this.viewModel.setConnectionTerminatedCallback((errorCode: number) => {
        this.stopClipboardSync();
        this.lifecycleManager.handleConnectionTerminated(errorCode);
      });

      // 设置分辨率变化回调（服务端屏幕旋转/分辨率变化时同步客户端布局）
      this.viewModel.setResolutionChangedCallback((width: number, height: number) => {
        this.lifecycleManager.handleServerResolutionChanged(width, height);
      });

      // 获取 surfaceId → 设置帧率 → 启动串流
      await this.launchStream();
      if (this.pageDisposed || this.streamExiting || this.viewModel.isStopping) return;
      this.streamStartedAtMs = Date.now();

      // 串流就绪后再做 AI 服务可用性探测，避免与启动链路抢带宽
      this.probeAiAvailableDeferred();

      await this.startClipboardSync();
      if (this.pageDisposed || this.streamExiting || this.viewModel.isStopping) return;

      // 超分辨率状态 Toast
      this.showUpscaleToast();

      // 启动后台保活（AVSession + 长时任务），防止退到后台时进程被冻结
      if (this.enableBackgroundTask) {
        await this.lifecycleManager.startBackgroundTask(this.context, this.appName || undefined);
        if (this.pageDisposed || this.streamExiting || this.viewModel.isStopping) {
          await this.lifecycleManager.stopBackgroundTask();
          return;
        }
      }

      // 启动按键拦截器与修饰键自愈看门狗（开关与注入 API 检查在
      // startKeyInterceptor 内部）。不能用 isConnected 复核：CONNECTED 等首帧
      // 才翻转，此处是 CONNECTING。需排除三类过期链路：连接已终止
      // （DISCONNECTED）；停止流程在原生 teardown 中尚未翻转状态（isStopping，
      // 此时停止入口的 resetState 清理已先行执行，重启将无人回收）；退出串流
      // （streamExiting：quit 清理已先行执行，重启会占用战报页的物理按键）
      if (!this.pageDisposed && !this.viewModel.isStopping && !this.streamExiting &&
          this.viewModel.connectionState !== StreamConnectionState.DISCONNECTED) {
        if (this.hotkeyHelpVisible) {
          // 帮助浮层显示期间不启动拦截器（浮层需接收物理按键且暂停转发主机），
          // 记入待恢复，浮层关闭后按当前设置补启动
          this.pendingHotkeyInterceptorStart = true;
        } else {
          this.inputHandler.startKeyInterceptor();
          this.inputHandler.startModifierWatchdog();
        }
      }

      // 启动鼠标全速轮询：优先 C++ Monitor，不可用时 DisplaySync 兜底。
      // 帮助浮层显示期间（启动异步链路执行中可能已由 Ctrl+Alt+Shift+X 打开）
      // 跳过，浮层关闭时经 finishHotkeyDialogRecovery → resumeMouseInterceptor
      // 补启动，避免弹窗期间的鼠标输入被送往主机；退出串流（streamExiting）
      // 同样跳过——quit 的清理已先行执行，启动会占用战报页的物理按键与鼠标
      if (!this.streamExiting && !this.menuMouseSuspended && !this.hotkeyHelpVisible) {
        const monitorOk = this.inputHandler.startMouseInterceptor(
          this.getXComponentWidthVp(),
          this.getXComponentHeightVp(),
          this.windowManager?.windowId ?? -1,
          this.windowManager?.isFullscreen ?? false
        );
        if (!monitorOk) {
          this.startMouseKeepAlive();
        }
      }

      // 初始化体感助手
      this.initializeGyroAssist();

      // 本地光标显示控制
      // showLocalCursor=true 时保持本地系统光标可见（双光标模式，需配合绝对鼠标模式使用）
      // showLocalCursor=false 时隐藏本地系统光标，仅显示远端视频流中的光标
      if (!this.viewModel.showLocalCursor) {
        try {
          pointer.setPointerVisibleSync(false);
          Logger.info('StreamPage', 'StreamPage: 已隐藏本地系统鼠标光标');
        } catch (e) {
          Logger.warn('StreamPage', 'StreamPage: 隐藏鼠标光标失败:', JSON.stringify(e));
        }
      } else {
        Logger.info('StreamPage', 'StreamPage: 本地光标模式已启用，保持系统光标可见');
      }
      
    } catch (err) {
      Logger.error('StreamPage', '开始串流失败:', err);
      // 启动失败时 launchStream 可能已启用帧率保活，这里幂等复位
      this.resetStreamFrameHints();
    } finally {
      this.streamStarting = false;
    }
  }
  
  /**
   * 收归的退出串流并返回：恢复窗口、延迟、AppNav.pop()。
   * 供 stopStreaming / quitGameAndReturn 复用，避免重复逻辑。
   */
  private async exitStreamAndReturn(): Promise<void> {
    await this.windowManager?.restoreWindow();
    await new Promise<void>((resolve) => setTimeout(resolve, 150));
    AppNav.pop();
  }

  /**
   * 生成当前串流战报（必须在 viewModel.stopStreaming/quitGame 清空 session 前调用）
   */
  private buildCurrentStreamReport(): BuiltStreamReport {
    const session = this.viewModel.getSession();
    const sessionStats = session ? session.getSummaryStats() : null;
    const stats = sessionStats || this.viewModel.performanceStats;
    const durationMs = this.streamStartedAtMs > 0 ? Date.now() - this.streamStartedAtMs : 0;
    const snapshot = new StreamReportStats();
    snapshot.fps = stats.fps;
    snapshot.renderedFps = stats.renderedFps;
    snapshot.bitrate = stats.bitrate;
    snapshot.latency = stats.latency;
    snapshot.hostLatency = stats.hostLatency;
    snapshot.networkLatency = stats.networkLatency;
    snapshot.packetLoss = stats.packetLoss;
    snapshot.decodedFrames = stats.decodedFrames;
    snapshot.droppedFrames = stats.droppedFrames;
    snapshot.globalAvgDecodeLatency = stats.globalAvgDecodeLatency;
    snapshot.globalAvgHostLatency = stats.globalAvgHostLatency;
    snapshot.globalAvgFps = stats.globalAvgFps;
    snapshot.droppedByL1 = stats.droppedByL1;
    snapshot.droppedByL2 = stats.droppedByL2;
    snapshot.droppedByL3 = stats.droppedByL3;
    snapshot.droppedByL4 = stats.droppedByL4;
    snapshot.droppedByL5 = stats.droppedByL5;
    if (sessionStats) {
      snapshot.hostMaxLuminance = sessionStats.hostMaxLuminance;
      snapshot.hostMaxFullFrame = sessionStats.hostMaxFullFrame;
      snapshot.hdrMode = sessionStats.hdrMode;
      snapshot.hdrBrightnessSource = sessionStats.hdrBrightnessSource;
      snapshot.hdrBrightnessOverride = sessionStats.hdrBrightnessOverride;
      snapshot.measuredSdrNits = sessionStats.measuredSdrNits;
      snapshot.measuredPeakNits = sessionStats.measuredPeakNits;
      snapshot.measuredFullFrameNits = sessionStats.measuredFullFrameNits;
      snapshot.sentSdrWhiteNits = sessionStats.sentSdrWhiteNits;
      snapshot.sentPeakNits = sessionStats.sentPeakNits;
      snapshot.sentFullFrameNits = sessionStats.sentFullFrameNits;
    }
    if (this.viewModel.streamConfig?.hdr) {
      try {
        const brightnessInfo = display.getBrightnessInfo(0);
        snapshot.phoneSdrNits = Math.round(brightnessInfo.sdrNits);
        snapshot.phonePeakNits = Math.round(brightnessInfo.sdrNits * brightnessInfo.maxHeadroom);
      } catch (_) {
        // 低版本系统无亮度诊断 API 时保持 0，不显示诊断卡片
      }
    }
    if (sessionStats) {
      snapshot.codecOutputFps = sessionStats.codecOutputFps;
      snapshot.codecOutputFrames = sessionStats.codecOutputFrames;
      snapshot.framesLost = sessionStats.framesLost;
      snapshot.totalFrames = sessionStats.totalFrames;
      snapshot.droppedByQueueOverflow = sessionStats.droppedByQueueOverflow;
      snapshot.droppedByTimeout = sessionStats.droppedByTimeout;
      snapshot.syncDrainEvents = sessionStats.syncDrainEvents;
      snapshot.syncDrainFrames = sessionStats.syncDrainFrames;
      snapshot.syncDecode = sessionStats.syncDecode;
      snapshot.hostPacedPresentationActive = sessionStats.hostPacedPresentationActive;
      snapshot.presentationPrepared = sessionStats.presentationPrepared;
      snapshot.presentationScheduled = sessionStats.presentationScheduled;
      snapshot.presentationExpired = sessionStats.presentationExpired;
      snapshot.presentationMissing = sessionStats.presentationMissing;
      snapshot.presentationFuture = sessionStats.presentationFuture;
      snapshot.presentationNonMonotonicDrops = sessionStats.presentationNonMonotonicDrops;
      snapshot.presentationRenderFallbacks = sessionStats.presentationRenderFallbacks;
      snapshot.presentationLeadUnder1Ms = sessionStats.presentationLeadUnder1Ms;
      snapshot.presentationLead1To2Ms = sessionStats.presentationLead1To2Ms;
      snapshot.presentationLead2To4Ms = sessionStats.presentationLead2To4Ms;
      snapshot.presentationLead4To8Ms = sessionStats.presentationLead4To8Ms;
      snapshot.presentationLeadAtLeast8Ms = sessionStats.presentationLeadAtLeast8Ms;
      snapshot.presentationPendingHighWater = sessionStats.presentationPendingHighWater;
    }
    const result = new BuiltStreamReport();
    result.stats = snapshot;
    result.config = createStreamReportConfigSnapshot(this.viewModel.streamConfig);
    result.durationMs = durationMs;
    result.data = buildStreamReportDataFromSnapshot(snapshot, result.config, this.appName || '远程游戏', durationMs);
    result.diagnosticsText = buildStreamDiagnosticsText(
      snapshot, result.config, this.appName || '远程游戏', durationMs);
    return result;
  }

  private async saveStreamDiagnostics(text: string): Promise<void> {
    if (text.length === 0) {
      return;
    }
    try {
      await PreferencesUtil.put(SettingsKeys.LAST_STREAM_DIAGNOSTICS, text).catch(() => {});
    } catch (err) {
      Logger.warn('StreamPage', '[StreamPage] 保存串流诊断失败:', JSON.stringify(err));
    }
  }

  private enrichStreamReportWithAi(report: BuiltStreamReport): void {
    const aiService = this.streamReportAiService;
    const nvHttp = this.aiKeyNvHttp;
    if (!aiService || !nvHttp) {
      return;
    }

    const requestId = ++this.streamReportAiRequestId;
    nvHttp.checkAiAvailable().then((available: boolean) => {
      if (requestId !== this.streamReportAiRequestId || !this.showStreamReport || !this.streamReportAiService) {
        return;
      }
      if (!available) {
        return;
      }
      this.streamReportData = markStreamReportAiLoading(report.data);
      aiService.summarize(report.data, report.stats, report.config, report.durationMs).then((aiReport: StreamReportData) => {
        if (requestId !== this.streamReportAiRequestId || !this.showStreamReport || !this.streamReportAiService) {
          return;
        }
        this.streamReportData = aiReport;
      }).catch((err: Error) => {
        Logger.warn('StreamPage', `[StreamPage] AI 串流战报总结失败: ${err.message}`);
        if (requestId === this.streamReportAiRequestId && this.showStreamReport) {
          this.streamReportData = report.data;
        }
      });
    }).catch((err: Error) => {
      Logger.warn('StreamPage', `[StreamPage] AI 串流战报可用性检查失败: ${err.message}`);
    });
  }

  // Public ArkUI fallback for legacy XComponent construction and older APIs.
  private startStreamDisplaySync(displayHz: number): void {
    if (this.pageDisposed || this.streamDisplaySync) return;
    try {
      this.streamDisplaySync = displaySync.create();
      this.streamDisplaySync.setExpectedFrameRateRange({ min: 0, max: displayHz, expected: displayHz });
      this.streamDisplaySync.on('frame', () => { this.streamDisplayCallbacks++; });
      // launchStream resumes after awaits: explicitly bind start to this window.
      this.getUIContext().runScopedTask(() => { this.streamDisplaySync?.start(); });
      this.stopMouseKeepAlive();
      Logger.info('StreamPage', `FrameRateRequest: path=DisplaySync expected=${displayHz}`);
    } catch (e) {
      if (this.streamDisplaySync) {
        try { this.streamDisplaySync.stop(); } catch (_) {}
        try { this.streamDisplaySync.off('frame'); } catch (_) {}
        this.streamDisplaySync = null;
      }
      Logger.warn('StreamPage', `DisplaySync 帧率请求失败: ${e}`);
    }
  }

  private startStreamFrameDiagnostics(displayHz: number): void {
    if (this.streamFrameDiagnosticTimer !== null) clearInterval(this.streamFrameDiagnosticTimer);
    this.streamDisplayCallbacks = 0;
    let lastTime = Date.now();
    this.streamFrameDiagnosticTimer = setInterval(() => {
      const now = Date.now();
      const seconds = Math.max(0.001, (now - lastTime) / 1000);
      let screenHz = 0;
      try { screenHz = display.getDefaultDisplaySync().refreshRate; } catch (_) {}
      const stats = this.viewModel.performanceStats;
      const path = this.xComponentFrameRequestActive
        ? 'XComponent'
        : this.streamDisplaySync !== null ? 'DisplaySync' : 'none';
      Logger.info('StreamPage', `FrameRateDiagnostics: rxFps=${stats.fps.toFixed(1)} submittedFps=${stats.renderedFps.toFixed(1)} decodeMs=${stats.globalAvgDecodeLatency.toFixed(1)} drops=${stats.droppedFrames} requestedHz=${displayHz} screenHz=${screenHz} path=${path} displaySyncActive=${this.streamDisplaySync !== null} displaySyncCallbackHz=${(this.streamDisplayCallbacks / seconds).toFixed(1)}`);
      this.streamDisplayCallbacks = 0;
      lastTime = now;
    }, 5000);
  }

  // Idempotent cleanup for stream end, startup failure and page destruction.
  private resetStreamFrameHints(): void {
    if (this.streamFrameDiagnosticTimer !== null) {
      clearInterval(this.streamFrameDiagnosticTimer);
      this.streamFrameDiagnosticTimer = null;
    }
    if (this.streamDisplaySync) {
      try { this.streamDisplaySync.stop(); } catch (_) {}
      try { this.streamDisplaySync.off('frame'); } catch (_) {}
      this.streamDisplaySync = null;
    }
    try {
      MoonBridge.setFrameRateKeepAlive(false);
    } catch (_) {}
    try {
      const frameNode = this.xComponentFrameRequestActive ? this.getUIContext().getFrameNodeById('streamSurface') : null;
      if (frameNode) {
        MoonBridge.setXComponentFrameRate(frameNode, 60);
      }
    } catch (_) {}
    this.xComponentFrameRequestActive = false;
  }

  private prepareStreamEndUiImmediate(): void {
    this.cancelUnhandledUsbDetection();
    this.inputHandler.resetState();
    this.inputHandler.stopMouseInterceptor();
    this.stopMouseKeepAlive();
    this.resetStreamFrameHints();
    try {
      pointer.setPointerVisibleSync(true);
    } catch (_) {}
  }

  /**
   * 无战报模式下，仍沿用原来的前台清理流程：停止后台保活并恢复窗口。
   */
  private async prepareStreamEndUi(): Promise<void> {
    this.prepareStreamEndUiImmediate();
    await this.lifecycleManager.stopBackgroundTask();
    await this.windowManager?.restoreWindow();
  }

  private stopClipboardSync(): void {
    this.clipboardStartGeneration++;
    this.remoteClipboardSequence = null;
    if (!this.clipboardSyncService) {
      return;
    }

    this.clipboardSyncService.stop();
    this.clipboardSyncService = null;
  }

  private async ensureClipboardPermissionGranted(): Promise<boolean> {
    try {
      const atManager = abilityAccessCtrl.createAtManager();
      const bundleInfo = await bundleManager.getBundleInfoForSelf(
        bundleManager.BundleFlag.GET_BUNDLE_INFO_WITH_APPLICATION
      );
      const tokenId = bundleInfo.appInfo.accessTokenId;
      const permission: Permissions = 'ohos.permission.READ_PASTEBOARD';

      let granted = atManager.checkAccessTokenSync(tokenId, permission) ===
        abilityAccessCtrl.GrantStatus.PERMISSION_GRANTED;

      if (!granted) {
        Logger.info('StreamPage', '[StreamPage] 请求剪贴板权限...');
        const result = await atManager.requestPermissionsFromUser(this.context, [permission]);
        granted = result.authResults.length > 0 &&
          result.authResults[0] === abilityAccessCtrl.GrantStatus.PERMISSION_GRANTED;
      }

      return granted;
    } catch (error) {
      Logger.error('StreamPage', '[StreamPage] 检查剪贴板权限失败:', error);
      return false;
    }
  }

  private async startClipboardSync(): Promise<void> {
    this.stopClipboardSync();
    const generation = this.clipboardStartGeneration;

    try {
      const enableClipboardSyncText = await PreferencesUtil.get(SettingsKeys.ENABLE_CLIPBOARD_SYNC_TEXT, false);
      const enableClipboardSyncImage = await PreferencesUtil.get(SettingsKeys.ENABLE_CLIPBOARD_SYNC_IMAGE, false);
      const clipboardPrivacyFilter = await PreferencesUtil.get<boolean>(SettingsKeys.CLIPBOARD_PRIVACY_FILTER, true);
      if (!enableClipboardSyncText && !enableClipboardSyncImage) {
        return;
      }

      if (generation !== this.clipboardStartGeneration || this.pageDisposed || this.streamExiting || this.viewModel.isStopping) return;
      const granted = await this.ensureClipboardPermissionGranted();
      if (generation !== this.clipboardStartGeneration || this.pageDisposed || this.streamExiting || this.viewModel.isStopping) return;
      if (!granted) {
        ToastQueue.show({ message: '未授予剪贴板权限，无法启用剪贴板同步', duration: 2000 });
        return;
      }

      const clipboardConfig = new ClipboardSyncConfig();
      clipboardConfig.enableSyncText = enableClipboardSyncText;
      clipboardConfig.enableSyncImage = enableClipboardSyncImage;
      clipboardConfig.privacyFilter = clipboardPrivacyFilter;
      const clipboardObserver: ClipboardSyncObserver = new StreamClipboardObserver();
      let blobTransport: SunshineClipboardBlobTransport | null = null;
      if (enableClipboardSyncImage) {
        const computer = ComputerManager.getInstance().getComputer(this.computerId);
        if (computer) {
          blobTransport = new SunshineClipboardBlobTransport(NvHttp.fromComputer(computer, this.context));
        } else {
          Logger.warn('StreamPage', `[StreamPage] 图片剪贴板同步已开启但找不到 computer(id=${this.computerId})，blob 通道不可用`);
        }
      }
      this.clipboardSyncService = new ClipboardSyncService(
        clipboardConfig,
        clipboardObserver,
        blobTransport
      );
      this.clipboardSyncService.start();
    } catch (error) {
      Logger.error('StreamPage', 'Failed to initialize clipboard sync:', error);
      if (generation === this.clipboardStartGeneration) this.stopClipboardSync();
    }
  }

  /**
   * 战报展示期间，真正的停流/退游戏在后台继续执行；关闭战报前再等待其收尾。
   */
  private runStreamShutdownInBackground(label: string, task: () => Promise<void>): void {
    if (this.pendingStreamShutdown) {
      Logger.info('StreamPage', `[StreamPage] ${label}流程已在进行中，忽略重复请求`);
      return;
    }

    this.pendingStreamShutdownLabel = label;
    this.pendingStreamShutdown = (async (): Promise<void> => {
      try {
        await task();
      } catch (err) {
        Logger.error('StreamPage', `[StreamPage] ${label}后台收尾失败:`, err);
      } finally {
        this.pendingStreamShutdown = null;
        this.pendingStreamShutdownLabel = '';
      }
    })();
  }

  private runDetachedAsyncTask(label: string, task: () => Promise<void>): void {
    task().catch((err: Error) => {
      Logger.error('StreamPage', `[StreamPage] ${label}失败:`, err);
    });
  }

  private async waitForPendingStreamShutdown(): Promise<void> {
    const pending = this.pendingStreamShutdown;
    if (!pending) {
      return;
    }

    ToastQueue.show({
      message: this.pendingStreamShutdownLabel
        ? `${this.pendingStreamShutdownLabel}，请稍候…`
        : '正在结束串流…',
      duration: 1200
    });
    await pending;
  }

  private async sendLockScreenShortcutBeforeDisconnect(): Promise<void> {
    if (!this.lockOnDisconnect) {
      return;
    }

    this.viewModel.getSession()?.sendKeys([0x5B, 0x4C]); // VK_LWIN + VK_L
    await new Promise<void>((resolve) => setTimeout(resolve, 500));
  }

  private async closeStreamReportAndReturn(): Promise<void> {
    if (this.isClosingStreamReport) {
      return;
    }

    this.isClosingStreamReport = true;
    try {
      await this.waitForPendingStreamShutdown();
      this.streamReportAiRequestId++;
      this.showStreamReport = false;
      await this.exitStreamAndReturn();
    } catch (err) {
      this.isClosingStreamReport = false;
      Logger.error('StreamPage', '[StreamPage] 关闭串流战报失败:', err);
    }
  }

  async stopStreaming(): Promise<void> {
    if (this.pendingStreamShutdown) {
      Logger.info('StreamPage', '[StreamPage] stopStreaming 已在执行，忽略重复调用');
      return;
    }

    // 丢弃帮助浮层相关的跨会话待恢复标记
    this.pendingHotkeyDialogRecovery = false;
    this.pendingHotkeyInterceptorStart = false;
    // 退出串流开始：浮层此后关闭不再恢复任何输入（战报页需要物理按键，
    // teardown 期间的恢复也无意义；页面销毁时随页面终结）
    this.streamExiting = true;
    this.lifecycleManager.cancelPendingReconnect();

    this.stopClipboardSync();
    this.clearFloatingHandleIdleTimer();
    this.releaseActiveDisplayLease();
    this.touchInputHandler.cancelActiveInput();
    this.clearDs5TouchIndicators();

    const report = this.buildCurrentStreamReport();
    await this.saveStreamDiagnostics(report.diagnosticsText);

    if (!this.endStreamReportEnabled) {
      await this.prepareStreamEndUi();
      await this.exitStreamAndReturn();
      this.runDetachedAsyncTask('后台停止串流', async (): Promise<void> => {
        await this.viewModel.stopStreaming();
        // teardown 完成后丢弃期间关闭浮层挂起的待恢复标记（退出串流不恢复）
        this.pendingHotkeyDialogRecovery = false;
        this.pendingHotkeyInterceptorStart = false;
      });
      return;
    }

    this.prepareStreamEndUiImmediate();
    this.streamReportData = report.data;
    this.streamDiagnosticsText = report.diagnosticsText;
    this.showStreamReport = true;
    this.enrichStreamReportWithAi(report);
    this.runStreamShutdownInBackground('正在断开串流', async (): Promise<void> => {
      await Promise.all([
        this.lifecycleManager.stopBackgroundTask(),
        this.viewModel.stopStreaming()
      ]);
      // teardown 完成后丢弃期间关闭浮层挂起的待恢复标记（退出串流不恢复）
      this.pendingHotkeyDialogRecovery = false;
      this.pendingHotkeyInterceptorStart = false;
    });
  }

  /**
   * 退出游戏并返回（请求服务器退出当前游戏，显示串流战报后再返回列表）
   */
  async quitGameAndReturn(): Promise<void> {
    if (this.pendingStreamShutdown) {
      Logger.info('StreamPage', '[StreamPage] quitGameAndReturn 已在执行，忽略重复调用');
      return;
    }

    // 丢弃帮助浮层相关的跨会话待恢复标记
    this.pendingHotkeyDialogRecovery = false;
    this.pendingHotkeyInterceptorStart = false;
    // 退出串流开始：浮层此后关闭不再恢复任何输入（战报页需要物理按键，
    // teardown 期间的恢复也无意义；页面销毁时随页面终结）
    this.streamExiting = true;
    this.lifecycleManager.cancelPendingReconnect();

    this.stopClipboardSync();
    this.clearFloatingHandleIdleTimer();
    this.releaseActiveDisplayLease();
    this.touchInputHandler.cancelActiveInput();

    const report = this.buildCurrentStreamReport();
    await this.saveStreamDiagnostics(report.diagnosticsText);
    this.prepareStreamEndUiImmediate();

    if (!this.endStreamReportEnabled) {
      await this.lifecycleManager.stopBackgroundTask();
      await this.sendLockScreenShortcutBeforeDisconnect();
      // Mark the quit in progress before navigation destroys the page, so
      // dispose() does not start a competing stop that skips the host quit.
      const quitPromise = this.viewModel.quitGame();
      await this.exitStreamAndReturn();
      this.runDetachedAsyncTask('后台退出游戏', async (): Promise<void> => {
        await quitPromise;
        // teardown 完成后丢弃期间关闭浮层挂起的待恢复标记（退出串流不恢复）
        this.pendingHotkeyDialogRecovery = false;
        this.pendingHotkeyInterceptorStart = false;
      });
      return;
    }

    this.streamReportData = report.data;
    this.streamDiagnosticsText = report.diagnosticsText;
    this.showStreamReport = true;
    this.enrichStreamReportWithAi(report);
    this.runStreamShutdownInBackground('正在退出游戏', async (): Promise<void> => {
      const stopBackgroundTaskPromise = this.lifecycleManager.stopBackgroundTask();
      await this.sendLockScreenShortcutBeforeDisconnect();

      await Promise.all([
        stopBackgroundTaskPromise,
        this.viewModel.quitGame()
      ]);
      // teardown 完成后丢弃期间关闭浮层挂起的待恢复标记（退出串流不恢复）
      this.pendingHotkeyDialogRecovery = false;
      this.pendingHotkeyInterceptorStart = false;
    });
  }

  /**
   * 重连串流（后台保活关闭时从后台恢复使用）
   * 静默停止当前会话，然后重新启动串流，不导航离开页面
   */
  async reconnectStreaming(): Promise<void> {
    if (!await this.confirmStreamPeer()) return;
    this.lifecycleManager.consumeReconnectAttempt();
    Logger.info('StreamPage', '[StreamPage] 开始重连串流...');
    try {
      this.stopClipboardSync();
      this.releaseActiveDisplayLease();

      // 先停止当前会话（静默，不导航不显示 toast）
      this.touchInputHandler.cancelActiveInput();
      this.clearDs5TouchIndicators();
      this.clearDs5TouchpadZoneVisualState();
      this.touchInputHandler.setDs5TouchpadSink(null);
      this.touchInputHandler.setDs5TouchpadFeedbackCallback(null);
      await this.viewModel.stopStreaming();
      if (this.pageDisposed || this.streamExiting) return;
      // stopStreaming() 等待期间可能重新收到触摸事件，启动新会话前再次清理。
      this.clearDs5TouchpadZoneVisualState();
      Logger.info('StreamPage', '[StreamPage] 旧会话已停止，开始重新连接...');

      // 重新配置窗口和尺寸（与初次连接共用同一流程，避免画面缩小/黑边）
      await this.configureStreamWindow();
      if (this.pageDisposed || this.streamExiting || this.viewModel.isStopping) return;

      // 获取 surfaceId → 设置帧率 → 启动串流
      await this.launchStream();
      if (this.pageDisposed || this.streamExiting || this.viewModel.isStopping) return;
      this.streamStartedAtMs = Date.now();

      // 连接终止时已停用键盘转发，重连成功后恢复（条件判断在 startKeyInterceptor
      // 内部；复核逻辑同 startStreaming：不能用等首帧才翻转的 isConnected，
      // 并经 isStopping 排除与停止流程的交叠）
      if (!this.pageDisposed && !this.viewModel.isStopping && !this.streamExiting &&
          this.viewModel.connectionState !== StreamConnectionState.DISCONNECTED) {
        if (this.hotkeyHelpVisible) {
          // 帮助浮层显示期间不启动拦截器（浮层需接收物理按键且暂停转发主机），
          // 记入待恢复，浮层关闭后按当前设置补启动
          this.pendingHotkeyInterceptorStart = true;
        } else {
          this.inputHandler.startKeyInterceptor();
          this.inputHandler.startModifierWatchdog();
        }
      }

      await this.startClipboardSync();
      if (this.pageDisposed || this.streamExiting || this.viewModel.isStopping) return;
      Logger.info('StreamPage', '[StreamPage] 重连串流已发起，等待首帧');

      ToastQueue.show({ message: '正在连接...' });
    } catch (err) {
      this.resetStreamFrameHints();
      Logger.error('StreamPage', '[StreamPage] 重连串流失败:', err);
      ToastQueue.show({ message: '重连失败，请手动重试' });
    }
  }
  
  /**
   * 发送超级指令 (Sunshine 功能)
   */
  async sendSuperCmd(cmdId: string): Promise<void> {
    try {
      const success = await this.viewModel.sendSuperCmd(cmdId);
      if (success) {
        ToastQueue.show({ message: '指令已发送' });
      } else {
        ToastQueue.show({ message: '指令发送失败' });
      }
    } catch (err) {
      ToastQueue.show({ message: `指令发送失败: ${(err as Error).message}` });
    }
  }

  /**
   * 执行快捷键（支持单次组合或多步序列）
   */
  sendShortcut(shortcut: Shortcut): void {
    const session = this.viewModel.getSession();
    if (!session) return;
    sendShortcutKeys((keys: number[]) => session.sendKeys(keys), shortcut.keys, shortcut.keySequence);
  }

  /**
   * 处理触摸事件
   */
  handleTouch(event: TouchEvent, coordinateSpace?: TouchEventCoordinateSpace): void {
    if (!this.viewModel.isConnected) {
      return;
    }
    if (this.gameLookMode) {
      this.handleGameLookTouch(event);
      return;
    }
    // 虚拟手柄显示时，默认不处理触摸输入（避免与虚拟按键手势竞争）
    // touchPassthrough 开启时允许共存
    if (this.viewModel.showController && !this.touchPassthrough &&
      !this.isDs5TouchMode(this.viewModel.touchMode)) {
      return;
    }
    this.touchInputHandler.setDs5TouchpadOutsideTouchEnabled(
      this.isDs5TouchMode(this.viewModel.touchMode) ||
      !this.viewModel.showController || this.touchPassthrough
    );
    this.touchInputHandler.handleTouchEvent(event, coordinateSpace);
  }

  private updateZoomedTouchTransformFallback(event: TouchEvent): void {
    const zoomed = this.videoScale > 1.001 ||
      Math.abs(this.videoTranslateX) > 0.5 ||
      Math.abs(this.videoTranslateY) > 0.5;
    if (!zoomed) {
      this.touchInputHandler.setCoordinateTransform(null);
      return;
    }
    const width = this.getXComponentWidthVp();
    const height = this.getXComponentHeightVp();
    const sample = (event.changedTouches && event.changedTouches.length > 0)
      ? event.changedTouches[0]
      : (event.touches && event.touches.length > 0 ? event.touches[0] : undefined);
    if (!sample || width <= 0 || height <= 0) {
      this.touchInputHandler.setCoordinateTransform(null);
      return;
    }
    if (typeof sample.windowX === 'number' && Number.isFinite(sample.windowX) &&
        typeof sample.windowY === 'number' && Number.isFinite(sample.windowY) &&
        this.xComponentActualWidthVp > 0 && this.xComponentActualHeightVp > 0) {
      const scale = this.videoScale > 0 ? this.videoScale : 1;
      const surfaceLeft = this.xComponentGlobalLeftVp - this.containerGlobalLeftVp;
      const surfaceTop = this.xComponentGlobalTopVp - this.containerGlobalTopVp;
      const expectedLocalX =
        (sample.windowX - this.containerGlobalLeftVp - this.videoTranslateX) / scale - surfaceLeft;
      const expectedLocalY =
        (sample.windowY - this.containerGlobalTopVp - this.videoTranslateY) / scale - surfaceTop;
      const driftX = expectedLocalX - sample.x;
      const driftY = expectedLocalY - sample.y;
      const outOfBounds = sample.x < -0.5 || sample.y < -0.5 ||
        sample.x > width + 0.5 || sample.y > height + 0.5;
      if (outOfBounds || Math.abs(driftX) > 2.5 || Math.abs(driftY) > 2.5) {
        const clampedDx = driftX;
        const clampedDy = driftY;
        this.touchInputHandler.setCoordinateTransform((lx: number, ly: number): PointXY => {
          return {
            x: Math.max(0, Math.min(width, lx + clampedDx)),
            y: Math.max(0, Math.min(height, ly + clampedDy))
          };
        });
        return;
      }
    }
    this.touchInputHandler.setCoordinateTransform(null);
  }

  /**
   * 虚拟手柄覆盖层已经处理过系统手势后的底层触摸分发。
   * DS5 模式下空白触点由覆盖层显式转发到这里，避免依赖兄弟节点穿透。
   */
  private handleTouchAfterSystemGesture(event: TouchEvent,
    coordinateSpace?: TouchEventCoordinateSpace): void {
    if (event.source === SourceType.Mouse) return;
    if (this.isTouchOverrideEnabled) {
      this.panZoomHandler.handleTouchEvent(event);
      return;
    }
    if (!coordinateSpace) {
      this.updateZoomedTouchTransformFallback(event);
    }
    this.handleTouch(event, coordinateSpace);
  }

  private getDs5TouchCoordinateSpace(): TouchEventCoordinateSpace | undefined {
    const width = this.getXComponentWidthVp();
    const height = this.getXComponentHeightVp();
    if (width <= 0 || height <= 0) return undefined;
    const surfaceLeft = this.xComponentGlobalLeftVp - this.containerGlobalLeftVp;
    const surfaceTop = this.xComponentGlobalTopVp - this.containerGlobalTopVp;
    const scale = this.videoScale > 0 ? this.videoScale : 1;
    return {
      width: width,
      height: height,
      toSurfacePoint: (x: number, y: number): PointXY => {
        return TouchpadZoneGeometry.toSurfacePoint(x, y, surfaceLeft, surfaceTop,
          this.xComponentOffsetX, this.xComponentOffsetY, scale, this.videoTranslateX, this.videoTranslateY);
      }
    };
  }

  private handleVirtualControllerSystemTouchGesture(event: TouchEvent): boolean {
    if (event.source === SourceType.Mouse) return false;
    if (this.viewModel.isConnected && this.isDs5TouchMode(this.viewModel.touchMode)) {
      this.prepareDs5TouchpadZoneTouch();
      this.updateDs5TouchpadZoneTouchVisibility(event);
    }
    return this.handleSystemTouchGesture(event);
  }

  /**
   * Match Android's resize ownership: a DOWN can resize only when the outline
   * was already visible before that touch. The touch itself may reveal the zone,
   * but it cannot retroactively turn the same DOWN into an edit gesture.
   */
  private prepareDs5TouchpadZoneTouch(): void {
    this.touchInputHandler.setDs5TouchpadZoneResizeEnabled(this.shouldShowDs5TouchpadZone());
  }

  private handleDs5TouchpadFeedback(feedback: Ds5TouchpadFeedback): void {
    if (feedback.type === DS5_TOUCH_FEEDBACK_CANCEL) {
      this.clearDs5TouchIndicators();
      return;
    }

    if (feedback.pointerId < 0) return;
    // pointerId 可能被复用：新触点激活时取消旧的淡出移除定时器，
    // 否则 140ms 后活跃触点会被旧定时器误删。
    if (feedback.type === DS5_TOUCH_FEEDBACK_DOWN ||
      feedback.type === DS5_TOUCH_FEEDBACK_MOVE ||
      feedback.type === DS5_TOUCH_FEEDBACK_CLICK_DOWN) {
      const pending = this.ds5TouchFadeTimers.get(feedback.pointerId);
      if (pending !== undefined) {
        clearTimeout(pending);
        this.ds5TouchFadeTimers.delete(feedback.pointerId);
      }
    }
    const current = this.ds5TouchIndicators;
    let found = false;
    const next: Ds5TouchIndicator[] = [];
    for (let i = 0; i < current.length; i++) {
      const indicator = current[i];
      if (indicator.pointerId !== feedback.pointerId) {
        next.push(indicator);
        continue;
      }

      found = true;
      const updated: Ds5TouchIndicator = {
        pointerId: indicator.pointerId,
        x: feedback.x,
        y: feedback.y,
        contactActive: indicator.contactActive,
        clickPressed: indicator.clickPressed,
        opacity: 1,
        scale: 1
      };
      if (feedback.type === DS5_TOUCH_FEEDBACK_DOWN ||
        feedback.type === DS5_TOUCH_FEEDBACK_MOVE) {
        updated.contactActive = true;
        updated.clickPressed = false;
      } else if (feedback.type === DS5_TOUCH_FEEDBACK_UP) {
        updated.contactActive = false;
        updated.scale = 0.82;
        updated.opacity = 0.82;
      } else if (feedback.type === DS5_TOUCH_FEEDBACK_CLICK_DOWN) {
        updated.clickPressed = true;
        updated.scale = 1.12;
      } else if (feedback.type === DS5_TOUCH_FEEDBACK_CLICK_UP) {
        updated.clickPressed = false;
        updated.contactActive = false;
        updated.scale = 0.78;
        updated.opacity = 0.72;
      }
      next.push(updated);
    }

    if (!found && (feedback.type === DS5_TOUCH_FEEDBACK_DOWN ||
      feedback.type === DS5_TOUCH_FEEDBACK_CLICK_DOWN)) {
      const created: Ds5TouchIndicator = {
        pointerId: feedback.pointerId,
        x: feedback.x,
        y: feedback.y,
        contactActive: feedback.type === DS5_TOUCH_FEEDBACK_DOWN,
        clickPressed: feedback.type === DS5_TOUCH_FEEDBACK_CLICK_DOWN,
        opacity: 1,
        scale: feedback.type === DS5_TOUCH_FEEDBACK_CLICK_DOWN ? 1.12 : 1
      };
      next.push(created);
    }

    this.ds5TouchIndicators = next;
    let shouldScheduleRemoval = feedback.type === DS5_TOUCH_FEEDBACK_CLICK_UP;
    if (feedback.type === DS5_TOUCH_FEEDBACK_UP) {
      for (let i = 0; i < this.ds5TouchIndicators.length; i++) {
        const indicator = this.ds5TouchIndicators[i];
        if (indicator.pointerId === feedback.pointerId && !indicator.clickPressed) {
          shouldScheduleRemoval = true;
          break;
        }
      }
    }
    if (shouldScheduleRemoval) {
      this.scheduleDs5TouchIndicatorRemoval(feedback.pointerId);
    }
  }

  private scheduleDs5TouchIndicatorRemoval(pointerId: number): void {
    const previous = this.ds5TouchFadeTimers.get(pointerId);
    if (previous !== undefined) clearTimeout(previous);
    const timer = setTimeout(() => {
      this.ds5TouchIndicators = this.ds5TouchIndicators.filter(
        (indicator: Ds5TouchIndicator): boolean => indicator.pointerId !== pointerId
      );
      this.ds5TouchFadeTimers.delete(pointerId);
    }, 140);
    this.ds5TouchFadeTimers.set(pointerId, timer);
  }

  private clearDs5TouchIndicators(): void {
    this.ds5TouchFadeTimers.forEach((timer: number): void => {
      clearTimeout(timer);
    });
    this.ds5TouchFadeTimers.clear();
    this.ds5TouchIndicators = [];
  }

  /** 显示 DS5 区域轮廓，行为与 Android 的 showZoneReveal() 一致。 */
  private showDs5TouchpadZoneReveal(): void {
    if (!this.isDs5TouchMode(this.viewModel.touchMode)) return;
    if (this.ds5TouchpadZoneRevealTimer !== -1) {
      clearTimeout(this.ds5TouchpadZoneRevealTimer);
    }
    this.ds5TouchpadZoneRevealVisible = true;
    this.ds5TouchpadZoneRevealTimer = setTimeout(() => {
      this.ds5TouchpadZoneRevealTimer = -1;
      this.ds5TouchpadZoneRevealVisible = false;
    }, 5000);
  }

  /**
   * 对齐 Android TouchpadZoneOverlayView：任意屏幕触摸期间显示区域，
   * 抬起后保留一个很短的尾迹，避免轮廓在 UP 时瞬间跳变。
   */
  private updateDs5TouchpadZoneTouchVisibility(event: TouchEvent): void {
    this.updateDs5TouchActiveIds(event);
    if (this.ds5TouchActiveIds.size > 0) {
      if (this.ds5TouchpadZoneTouchFadeTimer !== -1) {
        clearTimeout(this.ds5TouchpadZoneTouchFadeTimer);
        this.ds5TouchpadZoneTouchFadeTimer = -1;
      }
      this.ds5TouchpadZoneTouchVisible = true;
      return;
    }

    if (event.type === TouchType.Cancel || event.type === TouchType.Up) {
      if (this.ds5TouchpadZoneTouchFadeTimer !== -1) {
        clearTimeout(this.ds5TouchpadZoneTouchFadeTimer);
      }
      this.ds5TouchpadZoneTouchFadeTimer = setTimeout(() => {
        this.ds5TouchpadZoneTouchFadeTimer = -1;
        this.ds5TouchpadZoneTouchVisible = false;
      }, 250);
    }
  }

  /**
   * ArkUI 在部分设备上会在 UP 事件中继续携带已抬起的触点，
   * 因此不能只依赖 event.touches.length 判断是否还有活动触点。
   */
  private updateDs5TouchActiveIds(event: TouchEvent): void {
    if (event.type === TouchType.Cancel) {
      this.ds5TouchActiveIds.clear();
      return;
    }

    if (event.type === TouchType.Down || event.type === TouchType.Move) {
      for (let i = 0; i < event.touches.length; i++) {
        this.ds5TouchActiveIds.add(event.touches[i].id);
      }
      for (let i = 0; i < event.changedTouches.length; i++) {
        this.ds5TouchActiveIds.add(event.changedTouches[i].id);
      }
      return;
    }

    if (event.type !== TouchType.Up) return;

    for (let i = 0; i < event.changedTouches.length; i++) {
      this.ds5TouchActiveIds.delete(event.changedTouches[i].id);
    }
    if (event.touches.length === 0) {
      this.ds5TouchActiveIds.clear();
      return;
    }

    // 保留仍在屏幕上的触点，同时排除平台在 UP 中重复报告的已抬起触点。
    for (let i = 0; i < event.touches.length; i++) {
      const touch = event.touches[i];
      let isChangedTouch = false;
      for (let j = 0; j < event.changedTouches.length; j++) {
        if (event.changedTouches[j].id === touch.id) {
          isChangedTouch = true;
          break;
        }
      }
      if (!isChangedTouch) this.ds5TouchActiveIds.add(touch.id);
    }
  }

  private clearDs5TouchpadZoneVisualState(): void {
    if (this.ds5TouchpadZoneRevealTimer !== -1) {
      clearTimeout(this.ds5TouchpadZoneRevealTimer);
      this.ds5TouchpadZoneRevealTimer = -1;
    }
    if (this.ds5TouchpadZoneTouchFadeTimer !== -1) {
      clearTimeout(this.ds5TouchpadZoneTouchFadeTimer);
      this.ds5TouchpadZoneTouchFadeTimer = -1;
    }
    this.ds5TouchpadZoneRevealVisible = false;
    this.ds5TouchpadZoneTouchVisible = false;
    this.ds5TouchpadZoneResizing = false;
    this.touchInputHandler.setDs5TouchpadZoneResizeEnabled(false);
    this.ds5TouchActiveIds.clear();
  }

  private shouldShowDs5TouchpadZone(): boolean {
    return this.ds5TouchpadZoneRevealVisible ||
      this.ds5TouchpadZoneTouchVisible ||
      this.ds5TouchIndicators.length > 0;
  }

  /**
   * 处理本地系统触摸手势。
   *
   * 启用三指输入法手势后，三指同时触摸用于唤出 HarmonyOS IME，
   * 优先于远端触摸输入和双指缩放。
   * 触发后持续吞掉本组三指，避免远端收到半截多指触摸或鼠标拖拽。
   */
  private handleSystemTouchGesture(event: TouchEvent): boolean {
    const enableThreeFingerIme = this.viewModel.inputSettings?.enableThreeFingerIme ?? true;
    const result = this.threeFingerImeGestureHandler.handleTouchEvent(
      event, enableThreeFingerIme && this.viewModel.isConnected);
    if (result === ThreeFingerImeGestureResult.TRIGGERED) {
      this.touchInputHandler.cancelActiveInput();
      this.panZoomHandler.cancelActiveGesture();
      if (this.showKeyboardPanel) {
        // 三指再次触发时主动关闭；hide() 会同步解除锁定。
        this.imeManager.hide();
      } else {
        this.showVirtualKeyboard = false;
        // 三指呼出的 IME 默认锁定：画面失焦事件只能触发重新显示，
        // 仅再次三指或工具条关闭按钮可以主动关闭。
        this.imePanelLocked = true;
        this.imeManager.setLocked(true);
        this.imeManager.show();
      }
    }
    return result !== ThreeFingerImeGestureResult.PASS_THROUGH;
  }

  /**
   * 设置触摸模式
   */
  setTouchMode(mode: string): void {
    const nextMode = mode as TouchMode;
    if (nextMode === TouchMode.DS5_TOUCHPAD_ZONE && this.viewModel.isConnected &&
      !this.viewModel.isDs5TouchpadSupported()) {
      ToastQueue.show({ message: '主机未启用 DS5 触控板协议', duration: 2200 });
      return;
    }

    this.touchInputHandler.cancelActiveInput();
    this.clearDs5TouchIndicators();
    if (this.isDs5TouchMode(nextMode) && this.isTouchOverrideEnabled) {
      this.isTouchOverrideEnabled = false;
      this.panZoomHandler.cancelActiveGesture();
    }
    this.viewModel.setTouchMode(nextMode);
    this.touchInputHandler.setMode(this.toTouchInputMode(nextMode));
    if (this.isDs5TouchMode(nextMode)) {
      // The menu can cover the stream surface while this callback runs. Keep
      // the reveal alive so it remains visible after the menu disappears.
      this.showDs5TouchpadZoneReveal();
    } else {
      this.clearDs5TouchpadZoneVisualState();
    }
    Logger.info('StreamPage', `StreamPage: 触摸模式切换为 ${mode}`);
  }

  private isDs5TouchMode(mode: TouchMode): boolean {
    return mode === TouchMode.DS5_TOUCHPAD_ZONE;
  }

  private toTouchInputMode(mode: TouchMode): TouchInputMode {
    switch (mode) {
      case TouchMode.DIRECT:
        return TouchInputMode.DIRECT;
      case TouchMode.MOUSE:
        return TouchInputMode.MOUSE;
      case TouchMode.DS5_TOUCHPAD_ZONE:
        return TouchInputMode.DS5_TOUCHPAD_ZONE;
      case TouchMode.TRACKPAD:
      default:
        return TouchInputMode.TRACKPAD;
    }
  }
  
  /**
   * 强制切换到 USB 驱动模式
   */
  async forceUsbDriverMode(): Promise<void> {
    try {
      const success = await this.gamepadManager.forceUsbDriverMode();
      if (success) {
        const modeDesc = this.gamepadManager.getInputModeDescription();
        ToastQueue.show({ 
          message: `已切换到: ${modeDesc}`,
          duration: 3000
        });
        Logger.info('StreamPage', `StreamPage: 已切换输入模式 -> ${modeDesc}`);
      } else {
        ToastQueue.show({ 
          message: '切换失败，请重试',
          duration: 2000
        });
      }
    } catch (err) {
      Logger.error('StreamPage', '强制 USB 驱动模式切换失败:', err);
      ToastQueue.show({ 
        message: '切换失败: ' + (err as Error).message,
        duration: 2000
      });
    }
  }

  @SuppressWarnings({ rules: [SuppressWarningsType.COMPATIBILITY] })
  build() {
    NavDestination() {
      Column() {
        Stack() {
          // 视频渲染层 — 包裹在独立 Stack 中实现 9 宫格定位 + 偏移
      Stack() {
        XComponent({
          id: 'streamSurface',
          type: XComponentType.SURFACE,
          controller: this.xComponentController
        })
          .onLoad(() => {
            Logger.info('StreamPage', 'XComponent 加载完成');
            this.xComponentSurfaceAlive = true;
            if (this.streamStarting || this.viewModel.isConnected || this.viewModel.isConnecting ||
              this.pageDisposed || this.streamExiting) {
              Logger.warn('StreamPage', 'XComponent onLoad: 串流已启动/正在启动或页面已退出，跳过重复启动');
              return;
            }
            this.startStreaming();
          })
          .onDestroy(() => {
            Logger.info('StreamPage', 'XComponent 销毁');
            this.xComponentSurfaceAlive = false;
            this.resetStreamFrameHints();
            this.touchInputHandler.cancelActiveInput();
            this.resetGameLookTouch();
            if (!this.pageDisposed && !this.streamExiting && !this.pendingStreamShutdown &&
              (this.viewModel.isConnected || this.viewModel.isConnecting || this.streamStarting)) {
              Logger.warn('StreamPage', 'XComponent 提前销毁，安全停止串流会话');
              this.stopStreaming();
            }
          })
          .width(this.xComponentWidth)
          .height(this.xComponentHeight)
          .offset({ x: this.xComponentOffsetX, y: this.xComponentOffsetY })
          .attributeModifier(this.aihdrModifier)
          .hitTestBehavior(this.viewModel.showController &&
            (!this.touchPassthrough && !this.gameLookMode && !this.isDs5TouchMode(this.viewModel.touchMode))
            ? HitTestMode.None : HitTestMode.Default)
          .onTouch((event: TouchEvent) => {
            // 过滤鼠标源触摸事件：物理鼠标点击会同时触发 .onMouse 和 .onTouch，
            // 鼠标事件已在 .onMouse 中处理，此处跳过避免重复发送为触摸
            if (event.source === SourceType.Mouse) return;
            if (this.gameLookMode && this.viewModel.isConnected) {
              if (this.handleSystemTouchGesture(event)) {
                this.resetGameLookTouch();
                return;
              }
              if (this.handleGameLookTouch(event)) {
                return;
              }
            }
            // 系统手势和双指缩放可能消费后续事件，先更新 DS5 区域的视觉状态，
            // 确保它们结束时也能正确收起轮廓。
            if (this.viewModel.isConnected && this.isDs5TouchMode(this.viewModel.touchMode)) {
              this.prepareDs5TouchpadZoneTouch();
              this.updateDs5TouchpadZoneTouchVisibility(event);
            }
            if (this.handleSystemTouchGesture(event)) return;
            this.handleTouchAfterSystemGesture(event);
            if (event.type === TouchType.Up && event.touches.length <= 1) {
              this.maybeShowEntryGuide();
              this.scheduleAutoTextFocusProbe();
            }
          })
          .onMouse((event: MouseEvent) => {
            // 物理鼠标事件处理 → 委托给输入处理器
            this.inputHandler.handleMouseEvent(event, this.getUIContext().vp2px(1));
          })
          .onAxisEvent((event: AxisEvent) => {
            // 鼠标滚轮事件处理 → 委托给输入处理器
            this.inputHandler.handleAxisEvent(event);
          })
          .onAreaChange((_oldArea: Area, newArea: Area) => {
            // 更新 XComponent 实际渲染尺寸（窗口模式下 '100%' 的实际 vp 值）
            const w = newArea.width as number;
            const h = newArea.height as number;
            if (w > 0 && h > 0) {
              this.xComponentActualWidthVp = w;
              this.xComponentActualHeightVp = h;
              this.inputHandler.updateXComponentActualSize(w, h);
            }
            // 获取 XComponent 在屏幕上的精确位置，用于绝对模式鼠标坐标转换
            const globalPos = newArea.globalPosition;
            if (globalPos) {
              const screenX = globalPos.x as number;
              const screenY = globalPos.y as number;
              this.xComponentGlobalLeftVp = screenX;
              this.xComponentGlobalTopVp = screenY;
              this.inputHandler.updateXComponentScreenPosition(screenX, screenY);
            }
          })
      }
      .width('100%')
      .height('100%')
      .alignContent(this.xComponentAlignment)
      .clip(true)
      .onAreaChange((_oldArea: Area, newArea: Area) => {
        const w = newArea.width as number;
        const h = newArea.height as number;
        void this.handleVideoViewportAreaChange(w, h);
      })
      .scale({
        x: this.videoScale,
        y: this.videoScale,
        centerX: 0,
        centerY: 0
      })
      .translate({
        x: this.videoTranslateX,
        y: this.videoTranslateY
      })

      // 连接状态层
      if (this.viewModel.isConnecting) {
        this.ConnectingOverlay()
      }

      // 错误提示层
      if (this.viewModel.hasError) {
        Column() {
          this.ErrorOverlay()
        }
        .width('100%')
        .alignItems(HorizontalAlign.Center)
        .position({ bottom: 56 })
        .hitTestBehavior(HitTestMode.Transparent)
      }

      // 网络质量警告层（对齐 Android connectionStatusUpdate 行为）
      if (this.viewModel.isConnected && this.connectionPoor) {
        Column() {
          this.ConnectionWarningOverlay()
        }
        .width('100%')
        .alignItems(HorizontalAlign.Center)
        .position({ bottom: 56 })
        .hitTestBehavior(HitTestMode.None)
      }

      // 性能监控层
      if (this.viewModel.isConnected && this.viewModel.showOverlay) {
        PerformanceOverlay({
          viewModel: this.viewModel,
          screenWidth: this.viewModel.displayInfo.screenWidth,
          screenHeight: this.viewModel.displayInfo.screenHeight
        })
      }

      // UU 风格右半屏 3D 视角滑动区（位于虚拟按键与 WASD 摇杆下方，右侧按键可正常点击，空白区滑动旋转视角）
      if (this.viewModel.isConnected && (this.showCameraLookZone || this.cameraLookZoneEditMode) && !this.showStreamReport) {
        RightCameraLookZone({
          editMode: this.cameraLookZoneEditMode,
          inputEnabled: !this.menuMouseSuspended && !this.hotkeyHelpVisible && !this.rightDockEditorOpen && !this.wasdEditMode && !this.customKeyEditMode && this.streamWindowFocused,
          config: this.cameraLookZoneConfig,
          onMouseMove: (dx: number, dy: number): void => {
            MoonBridge.sendMouseMove(dx, dy);
          },
          onMouseButton: (button: number, isDown: boolean): void => {
            MoonBridge.sendMouseButton(isDown ? BUTTON_ACTION_PRESS : BUTTON_ACTION_RELEASE, button);
          },
          onConfigChange: (cfg: CameraLookZoneConfig): void => {
            this.cameraLookZoneConfig = cfg;
          },
          onExitEditMode: (): void => {
            this.cameraLookZoneEditMode = false;
            saveCameraLookZoneConfig(this.cameraLookZoneConfig).catch(() => {});
            ToastQueue.show({ message: '3D 视角滑动区已保存', duration: 1500 });
          }
        })
          .zIndex(this.cameraLookZoneEditMode ? 30 : 0)
      }

      // 虚拟控制器层（动态避让底部快捷键栏与安全区，支持偏移与可视化编辑）
      if (this.viewModel.isConnected && this.viewModel.showController) {
        Stack() {
          VirtualControllerOverlay({
            touchPassthrough: $touchPassthrough,
            allowUnderlyingTouch: this.gameLookMode || this.isDs5TouchMode(this.viewModel.touchMode),
            controllerScale: $controllerScaleValue,
            mirrorX: this.controllerMirrorX,
            controllerOpacity: $controllerOpacityValue,
            onlyL3R3: this.viewModel.inputSettings?.onlyL3R3 ?? false,
            showGuideButton: this.viewModel.inputSettings?.showGuideButton ?? true,
            vibrateOsc: this.viewModel.inputSettings?.vibrateOsc ?? true,
            halfHeightPortrait: this.viewModel.inputSettings?.halfHeightOscPortrait ?? true,
            onInput: (input) => {
              this.viewModel.sendInput(input);
            },
            onSystemTouchGesture: (event: TouchEvent): boolean => {
              return this.handleVirtualControllerSystemTouchGesture(event);
            },
            onUnderlyingTouch: (event: TouchEvent): void => {
              this.handleTouchAfterSystemGesture(event, this.getDs5TouchCoordinateSpace());
            },
            onUnderlyingMouse: (event: MouseEvent): void => {
              const point = this.getDs5TouchCoordinateSpace()?.toSurfacePoint(event.x, event.y);
              this.inputHandler.handleMouseEvent(event, this.getUIContext().vp2px(1), point?.x, point?.y);
            },
            onUnderlyingAxis: (event: AxisEvent): void => {
              this.inputHandler.handleAxisEvent(event);
            }
          })
        }
        .width('100%')
        .height('100%')
        .padding({ bottom: this.getGamepadBottomClearanceVp() })
        .translate({ x: this.gamepadOffsetX, y: this.gamepadOffsetY })
        .hitTestBehavior(HitTestMode.Transparent)
      }

      // 虚拟手柄布局编辑模式浮层（拖动偏移 + 实时缩放/透明度 + 重置/完成）
      if (this.viewModel.isConnected && this.viewModel.showController && this.gamepadEditMode) {
        this.GamepadLayoutEditorOverlay()
      }

      // DS5 区域触控板只提供轻量视觉提示，触摸仍由底层 XComponent 接收。
      if (this.viewModel.isConnected && this.viewModel.touchMode === TouchMode.DS5_TOUCHPAD_ZONE) {
        this.Ds5TouchpadZoneOverlay()
      }

      // 区域 DS5 触控板本地回显层：只画触点，不拦截后续触摸。
      if (this.viewModel.isConnected && this.isDs5TouchMode(this.viewModel.touchMode) &&
        this.ds5TouchIndicators.length > 0) {
        this.Ds5TouchpadFeedbackOverlay()
      }

      // 自定义按键覆盖层
      if (this.showCustomKeys && this.viewModel.isConnected) {
        Column() {
          CustomKeyOverlay({
            inputEnabled: !this.menuMouseSuspended && !this.hotkeyHelpVisible && !this.rightDockEditorOpen && this.streamWindowFocused,
            onMouseLookMovement: (dx: number, dy: number): void => {
              if (!this.viewModel.isConnected || this.menuMouseSuspended || this.hotkeyHelpVisible || this.rightDockEditorOpen || !this.streamWindowFocused) return;
              this.customKeyManager?.handleMouseLookMovement(dx, dy);
            },
            editMode: $customKeyEditMode,
            profileVersion: this.customKeyProfileVersion,
            onKeyAction: (action: KeyAction, isDown: boolean): void => {
              this.customKeyManager?.handleAction(action, isDown);
            },
            onPulseAction: (action: KeyAction): void => {
              this.customKeyManager?.handlePulseAction(action);
            },
            onInputReset: (): void => { this.customKeyManager?.reset(); },
            onAnalogStickMovement: (stick: string, x: number, y: number): void => {
              this.customKeyManager?.handleAnalogStickMovement(stick, x, y);
            },
            onAnalogStickClick: (stick: string): void => {
              this.customKeyManager?.handleAnalogStickClick(stick);
            },
            onDPadDirectionChange: (direction: number): void => {
              this.customKeyManager?.handleDPadDirectionChange(direction);
            },
            onEditModeChanged: (editing: boolean): void => {
              this.customKeyEditMode = editing;
            },
            onProfileSwitched: (): void => {
              this.customKeyProfileVersion++;
              // 保存按 hostUuid + appId 隔离的游戏→配置关联
              if (this.appId > 0) {
                CustomKeyStore.getActiveProfileName().then((name) => {
                  if (name) {
                    PreferencesUtil.put(this.hostPrefKey(`customKeyProfile.${this.appId}`), name).catch(() => {});
                  }
                }).catch(() => {});
              }
            },
            onAiRecommend: async (gameName: string): Promise<AiKeyRecommendation> => {
              if (!this.aiKeyService) {
                throw new Error('AI 服务不可用（未连接到 Sunshine）');
              }
              return this.aiKeyService.getRecommendation(gameName);
            },
          })
        }
          .width('100%')
          .height('100%')
          // 编辑模式: Default — 子组件正常交互，不穿透到游戏流
          // 游玩模式: Transparent — 空白区域穿透给 XComponent（按键自身 Block 阻断）
          .hitTestBehavior(this.customKeyEditMode ? HitTestMode.Default : HitTestMode.Transparent)
          .opacity(this.customKeyHitReady > 0 ? 1 : 0.99) // 父层刷新命中测试区域
      }

      // 移除悬浮菜单按钮，改用返回手势触发菜单

      // 王者荣耀风格虚拟 WASD 摇杆（支持拖动位置、缩放、透明度、重置）
      if (this.viewModel.isConnected && (this.showVirtualWasd || this.wasdEditMode) && !this.showStreamReport) {
        VirtualWasdOverlay({
          editMode: this.wasdEditMode,
          inputEnabled: !this.menuMouseSuspended && !this.hotkeyHelpVisible && !this.rightDockEditorOpen && this.streamWindowFocused,
          config: this.wasdConfig,
          onVirtualKeyEvent: (vk: number, isDown: boolean): void => {
            this.sendWasdKey(vk, isDown);
          },
          onConfigChange: (cfg: VirtualWasdConfig): void => {
            this.wasdConfig = cfg;
          },
          onExitEditMode: (): void => {
            this.wasdEditMode = false;
            saveVirtualWasdConfig(this.wasdConfig).catch(() => {});
            ToastQueue.show({ message: '摇杆布局已保存', duration: 1500 });
          }
        })
      }

      // 首次进入串流轻量引导胶囊
      if (this.viewModel.isConnected && this.showEntryGuide && !this.showKeyboardPanel) {
        Row({ space: 10 }) {
          Text('点左侧悬浮球打开菜单/退出 · 右侧快捷栏呼出键盘 · 点输入框自动弹键盘')
            .fontSize(12)
            .fontColor('#F1F5F9')
            .maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis })
          Button('知道了')
            .fontSize(11.5)
            .fontWeight(FontWeight.Medium)
            .fontColor('#0F1C22')
            .backgroundColor('#8EC5D0')
            .height(24)
            .padding({ left: 10, right: 10 })
            .borderRadius(12)
            .onClick(() => {
              this.dismissEntryGuide();
            })
        }
        .padding({ left: 14, right: 8, top: 6, bottom: 6 })
        .backgroundColor('#E616222B')
        .backdropBlur(20)
        .border({ width: 1, color: '#558EC5D0' })
        .borderRadius(18)
        .position({ top: 14, left: '50%' })
        .translate({ x: '-50%' })
      }

      // 左侧悬浮菜单球（支持纵向安全区拖动、闲置半透明与菜单隐藏开关）
      if (this.viewModel.isConnected && !this.hideLeftFloatingBall && !this.showKeyboardPanel && !this.showVirtualKeyboard && !this.showStreamReport) {
        Button() {
          Text('≡')
            .fontSize(20)
            .fontWeight(FontWeight.Bold)
            .fontColor('#F0F4FF')
        }
        .type(ButtonType.Circle)
        .width(42)
        .height(42)
        .backgroundColor('#E6181F2E')
        .backdropBlur(24)
        .border({ width: 1, color: '#2C374B' })
        .shadow({ radius: 10, color: '#55050913', offsetY: 2 })
        .opacity(this.floatingHandlesDimmed ? 0.35 : 1.0)
        .animation({ duration: 250, curve: Curve.EaseInOut })
        .position({
          left: 8,
          top: this.streamContainerHeightVp > 0
            ? Math.max(
                12,
                Math.min(
                  this.streamContainerHeightVp - 42 - 12 - this.bottomSafeHeight,
                  (this.streamContainerHeightVp - 42) / 2 + this.leftFloatingBallOffsetY
                )
              )
            : '50%'
        })
        .translate(this.streamContainerHeightVp > 0 ? { y: 0 } : { y: '-50%' })
        .gesture(
          PanGesture({ direction: PanDirection.Vertical })
            .onActionStart(() => {
              this.resetFloatingHandleIdleTimer();
              this.clampLeftFloatingBallOffsetForContainer();
              this.leftBallDragStartOffsetY = this.leftFloatingBallOffsetY;
            })
            .onActionUpdate((event: GestureEvent) => {
              const containerH = this.streamContainerHeightVp > 0
                ? this.streamContainerHeightVp
                : this.viewModel.displayInfo.screenHeight;
              const halfSpan = (containerH - 42) / 2;
              const minOffset = -Math.max(0, halfSpan - 12);
              const maxOffset = Math.max(0, halfSpan - 12 - this.bottomSafeHeight);
              const next = Math.round(this.leftBallDragStartOffsetY + event.offsetY);
              this.leftFloatingBallOffsetY = Math.max(minOffset, Math.min(maxOffset, next));
            })
            .onActionEnd(() => {
              PreferencesUtil.put(FLOATING_HANDLE_LEFT_OFFSET_Y_PREF_KEY, this.leftFloatingBallOffsetY).catch(() => {});
            })
        )
        .onClick(() => {
          this.resetFloatingHandleIdleTimer();
          this.showStreamMenu();
        })
      }

      // 右侧自定义快捷按钮栏（支持功能键、自定义图标快捷键、闲置半透明与隐藏开关）
      if (this.viewModel.isConnected && !this.hideRightQuickDock && !this.showKeyboardPanel && !this.showVirtualKeyboard && !this.showStreamReport) {
        RightQuickDock({
          items: this.rightDockItems,
          activeActions: this.getRightDockActiveActions(),
          dockOpacity: this.floatingHandlesDimmed ? 0.35 : 1.0,
          onAction: (item: RightDockItem): void => {
            this.resetFloatingHandleIdleTimer();
            this.handleRightDockAction(item);
          },
          onEdit: (): void => {
            this.resetFloatingHandleIdleTimer();
            this.openRightDockEditor();
          }
        })
      }

      // 系统键盘输入面板
      if (this.showKeyboardPanel) {
        this.KeyboardInputPanel()
      }

      // PC 虚拟键盘
      if (this.showVirtualKeyboard && this.viewModel.isConnected) {
        VirtualKeyboard({
          onVirtualKeyEvent: (vk: number, isDown: boolean): void => {
            const session = this.viewModel.getSession();
            if (session) {
              session.sendKeyboardInput(vk, isDown ? 0x03 : 0x04);
            }
          },
          onClose: (): void => {
            this.showVirtualKeyboard = false;
          },
        })
      }

      // 串流结束战报层（停止 session 后仍留在当前页，用户关闭后再返回）
      if (this.showStreamReport) {
        StreamSessionReport({
          data: this.streamReportData,
          diagnosticsText: this.streamDiagnosticsText,
          onClose: (): void => {
            this.closeStreamReportAndReturn();
          }
        })
      }

        }
        .width('100%')
        .layoutWeight(1)
        .backgroundColor(Color.Black)
        .onAreaChange((_oldArea: Area, newArea: Area) => {
          // 记录容器尺寸，供虚拟手柄旋转/尺寸变化动态约束使用
          const areaW = typeof newArea.width === 'number' ? newArea.width : 0;
          const areaH = typeof newArea.height === 'number' ? newArea.height : 0;
          if (areaW > 0 && areaH > 0 && (areaW !== this.streamContainerWidthVp || areaH !== this.streamContainerHeightVp)) {
            const hadPrevSize = this.streamContainerWidthVp > 0 && this.streamContainerHeightVp > 0;
            this.streamContainerWidthVp = areaW;
            this.streamContainerHeightVp = areaH;
            this.clampGamepadOffsetsForContainer();
            this.clampLeftFloatingBallOffsetForContainer();
            if (hadPrevSize) {
              this.resetOrClampPanZoomForContainer(areaW, areaH);
            }
          }
          // 记录容器全局原点，供画面之外的鼠标坐标换算使用（#152）
          const globalPos = newArea.globalPosition;
          if (globalPos) {
            const screenX = globalPos.x as number;
            const screenY = globalPos.y as number;
            this.containerGlobalLeftVp = screenX;
            this.containerGlobalTopVp = screenY;
            this.inputHandler.updateContainerOrigin(screenX, screenY);
          }
        })
        .onMouse((event: MouseEvent) => {
          // 视频画面之外的鼠标移动（letterbox/pillarbox 黑边）在容器层兜底转发（#152）；
          // 有交互弹层时不动主机光标，避免操作界面时误移动远端指针
          if (this.hasInteractiveOverlay()) return;
          this.inputHandler.handleContainerMouseEvent(event);
        })

        // 底部独立快捷键栏：位于顶层 Column 最底端，与上方远程画面 Stack 完全分离（0vp 遮挡）
        if (this.viewModel.isConnected && this.showBottomShortcutBar &&
          !this.showKeyboardPanel && !this.showVirtualKeyboard && !this.showStreamReport) {
          this.BottomShortcutBar()
        }
      }
      .width('100%')
      .height('100%')
      .backgroundColor(Color.Black)
    }
    .id(STREAM_FOCUS_KEY)
    .focusable(true)
    .defaultFocus(true)
    .onKeyEvent((event: KeyEvent) => {
      return this.inputHandler.handleKeyEvent(event);
    })
    .hideTitleBar(true)
    .onShown(() => this.onPageShow())
    .onHidden(() => this.onStreamPageHidden())
    .onBackPressed(() => this.onBackPress())
  }

  // ==================== UI Builders ====================

  private getDs5TouchIndicatorX(indicator: Ds5TouchIndicator): string {
    const zone = this.getDs5TouchpadZone();
    const x = zone.left + indicator.x * TouchpadZoneGeometry.width(zone);
    return (x * 100) + '%';
  }

  private getDs5TouchIndicatorY(indicator: Ds5TouchIndicator): string {
    const zone = this.getDs5TouchpadZone();
    const y = zone.top + indicator.y * TouchpadZoneGeometry.height(zone);
    return (y * 100) + '%';
  }

  private persistDs5TouchpadZone(zone: TouchpadZoneRect): void {
    const normalized = TouchpadZoneGeometry.clampZoneRect(
      zone.left, zone.top, zone.right, zone.bottom);
    const raw = TouchpadZoneGeometry.formatZoneRect(normalized);
    this.ds5TouchpadZoneRect = raw;
    this.touchInputHandler.setDs5TouchpadZone(normalized);
    this.showDs5TouchpadZoneReveal();
    PreferencesUtil.put(SettingsKeys.DS5_TOUCHPAD_ZONE_RECT, raw).catch((error: Error): void => {
      Logger.warn('StreamPage', `保存 DS5 触控板区域失败: ${error.message}`);
    });
  }

  @SuppressWarnings({ rules: [SuppressWarningsType.COMPATIBILITY] })
  @Builder
  Ds5TouchpadZoneOverlay() {
    if (this.shouldShowDs5TouchpadZone()) {
      Stack() {
        Stack() {
          Column()
            .width((TouchpadZoneGeometry.width(this.getDs5TouchpadZone()) * 100) + '%')
            .height((TouchpadZoneGeometry.height(this.getDs5TouchpadZone()) * 100) + '%')
            .position({
              x: (this.getDs5TouchpadZone().left * 100) + '%',
              y: (this.getDs5TouchpadZone().top * 100) + '%'
            })
            .backgroundColor('#24FFFFFF')
            .border({
              width: this.ds5TouchpadZoneResizing ? 3 : 2,
              color: this.ds5TouchpadZoneResizing ? '#FF5DADE2' : '#D9FFFFFF'
            })
            .borderRadius(8)
            .hitTestBehavior(HitTestMode.None)
        }
          .width(this.xComponentWidth)
          .height(this.xComponentHeight)
          .offset({ x: this.xComponentOffsetX, y: this.xComponentOffsetY })
          .hitTestBehavior(HitTestMode.None)
      }
        .width('100%')
        .height('100%')
        .alignContent(this.xComponentAlignment)
        .clip(true)
        .scale({
          x: this.videoScale,
          y: this.videoScale,
          centerX: 0,
          centerY: 0
        })
        .translate({
          x: this.videoTranslateX,
          y: this.videoTranslateY
        })
        .hitTestBehavior(HitTestMode.None)
    }
  }

  private getDs5TouchpadZone(): TouchpadZoneRect {
    return TouchpadZoneGeometry.parseZoneRect(this.ds5TouchpadZoneRect);
  }

  @Builder
  Ds5TouchpadFeedbackOverlay() {
    Stack() {
      Stack() {
        ForEach(this.ds5TouchIndicators, (indicator: Ds5TouchIndicator) => {
          Stack() {
            Circle()
              .width(Math.max(1, 42 * this.getCursorVisualScale()))
              .height(Math.max(1, 42 * this.getCursorVisualScale()))
              .fill(indicator.clickPressed ? '#45FFD166' : '#24FFFFFF')
              .border({
                width: Math.max(0.5, (indicator.clickPressed ? 2.5 : 1.5) * this.getCursorVisualScale()),
                color: indicator.clickPressed ? '#FFF4C15D' : '#CCFFFFFF'
              })
            Circle()
              .width(Math.max(1, (indicator.clickPressed ? 8 : 5) * this.getCursorVisualScale()))
              .height(Math.max(1, (indicator.clickPressed ? 8 : 5) * this.getCursorVisualScale()))
              .fill(indicator.clickPressed ? '#FFFFD166' : '#E6FFFFFF')
          }
            .width(Math.max(1, 42 * this.getCursorVisualScale()))
            .height(Math.max(1, 42 * this.getCursorVisualScale()))
            .position({
              x: this.getDs5TouchIndicatorX(indicator),
              y: this.getDs5TouchIndicatorY(indicator)
            })
            .translate({
              x: -Math.max(1, 42 * this.getCursorVisualScale()) / 2,
              y: -Math.max(1, 42 * this.getCursorVisualScale()) / 2
            })
            .opacity(indicator.opacity)
            .scale({
              x: indicator.scale,
              y: indicator.scale
            })
            .hitTestBehavior(HitTestMode.None)
        }, (indicator: Ds5TouchIndicator): string => String(indicator.pointerId))
      }
        .width(this.xComponentWidth)
        .height(this.xComponentHeight)
        .offset({ x: this.xComponentOffsetX, y: this.xComponentOffsetY })
        .hitTestBehavior(HitTestMode.None)
    }
      .width('100%')
      .height('100%')
      .alignContent(this.xComponentAlignment)
      .clip(true)
      .scale({
        x: this.videoScale,
        y: this.videoScale,
        centerX: 0,
        centerY: 0
      })
      .translate({
        x: this.videoTranslateX,
        y: this.videoTranslateY
      })
      .hitTestBehavior(HitTestMode.None)
  }

  /**
   * 虚拟手柄布局编辑模式浮层
   */
  @Builder
  GamepadLayoutEditorOverlay() {
    Stack({ alignContent: Alignment.Top }) {
      // 全屏拖拽区域
      Column()
        .width('100%')
        .height('100%')
        .backgroundColor('#28000000')
        .gesture(
          PanGesture({ direction: PanDirection.All })
            .onActionStart((event: GestureEvent) => {
              this.gamepadDragStartX = event.offsetX;
              this.gamepadDragStartY = event.offsetY;
              this.gamepadOriginOffsetX = this.gamepadOffsetX;
              this.gamepadOriginOffsetY = this.gamepadOffsetY;
            })
            .onActionUpdate((event: GestureEvent) => {
              this.gamepadOffsetX = Math.round(this.gamepadOriginOffsetX + (event.offsetX - this.gamepadDragStartX));
              this.gamepadOffsetY = Math.round(this.gamepadOriginOffsetY + (event.offsetY - this.gamepadDragStartY));
              this.clampGamepadOffsetsForContainer();
            })
            .onActionEnd(() => {
              this.saveGamepadLayout();
            })
        )

      // 顶部编辑工具条
      Column({ space: 8 }) {
        Row({ space: 8 }) {
          Text('编辑手柄位置')
            .fontSize(13)
            .fontWeight(FontWeight.Bold)
            .fontColor('#FFFFFF')
          Text(`偏移 (${Math.round(this.gamepadOffsetX)}, ${Math.round(this.gamepadOffsetY)})`)
            .fontSize(11)
            .fontColor('#94B7FF')
          Blank()
          Button('重置')
            .height(28)
            .fontSize(12)
            .padding({ left: 10, right: 10 })
            .backgroundColor('#222C3E')
            .fontColor('#B1BDD1')
            .borderRadius(8)
            .onClick(() => {
              this.resetGamepadLayout();
            })
          Button('完成')
            .height(28)
            .fontSize(12)
            .padding({ left: 12, right: 12 })
            .backgroundColor('#3261E7')
            .fontColor('#FFFFFF')
            .borderRadius(8)
            .onClick(async () => {
              const saved = await this.saveGamepadLayout();
              if (saved) {
                this.gamepadEditMode = false;
                ToastQueue.show({ message: '虚拟手柄布局已保存', duration: 1500 });
              } else {
                ToastQueue.show({ message: '虚拟手柄布局保存失败，请重试', duration: 1800 });
              }
            })
        }
        .width('100%')

        Row({ space: 8 }) {
          Text('大小').fontSize(11).fontColor('#B1BDD1').width(28)
          Slider({
            value: Math.round(this.controllerScaleValue * 100),
            min: 50,
            max: 200,
            step: 5,
            style: SliderStyle.OutSet
          })
            .layoutWeight(1)
            .selectedColor('#3261E7')
            .trackColor('#2C374B')
            .onChange((val: number) => {
              this.controllerScaleValue = Math.round(val) / 100;
              VirtualControllerOverlay.saveScale(this.controllerScaleValue);
            })
          Text(`${Math.round(this.controllerScaleValue * 100)}%`)
            .fontSize(11).fontColor('#94B7FF').width(38).textAlign(TextAlign.End)
        }
        .width('100%')

        Row({ space: 8 }) {
          Text('透明').fontSize(11).fontColor('#B1BDD1').width(28)
          Slider({
            value: Math.round(this.controllerOpacityValue * 100),
            min: 20,
            max: 100,
            step: 5,
            style: SliderStyle.OutSet
          })
            .layoutWeight(1)
            .selectedColor('#3261E7')
            .trackColor('#2C374B')
            .onChange((val: number) => {
              this.controllerOpacityValue = Math.round(val) / 100;
              VirtualControllerOverlay.saveOpacity(this.controllerOpacityValue);
              PreferencesUtil.put(SettingsKeys.OSC_OPACITY, Math.round(this.controllerOpacityValue * 100)).catch(() => {});
            })
          Text(`${Math.round(this.controllerOpacityValue * 100)}%`)
            .fontSize(11).fontColor('#94B7FF').width(38).textAlign(TextAlign.End)
        }
        .width('100%')
      }
      .width('90%')
      .constraintSize({ maxWidth: 420 })
      .padding(14)
      .margin({ top: 14 })
      .borderRadius(16)
      .backgroundColor('#F0181F2E')
      .backdropBlur(28)
      .border({ width: 1, color: '#2C374B' })
      .shadow({ radius: 14, color: '#66050913', offsetY: 4 })
      .hitTestBehavior(HitTestMode.Block)
    }
    .width('100%')
    .height('100%')
  }

  /**
   * 底部独立快捷键栏（支持折叠胶囊 ⌄/⌃、垂直拖拽把手 ↕、粘滞修饰键 Ctrl/Alt/Shift/Win、+ 自定义快捷键与长按删除）
   */
  @Builder
  BottomShortcutBar() {
    if (this.bottomBarCollapsed) {
      Row() {
        Row({ space: 4 }) {
          Text('⌃')
            .fontSize(13)
            .fontWeight(FontWeight.Bold)
            .fontColor('#334155')
          Text('快捷键')
            .fontSize(11.5)
            .fontWeight(FontWeight.Medium)
            .fontColor('#1E293B')
        }
        .height(28)
        .padding({ left: 12, right: 12 })
        .borderRadius(14)
        .backgroundColor('#F4F5F7FB')
        .border({ width: 1, color: '#1A0F172A' })
        .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.94 })
        .onClick(() => {
          this.bottomBarCollapsed = false;
        })
      }
      .width('100%')
      .justifyContent(FlexAlign.Center)
      .padding({ top: 4, bottom: 4 + Math.max(0, this.bottomBarOffsetY) })
      .backgroundColor(Color.Transparent)
      .hitTestBehavior(HitTestMode.Transparent)
    } else {
      Row() {
        // 垂直拖拽把手 ↕
        Text('↕')
          .fontSize(14)
          .fontWeight(FontWeight.Bold)
          .fontColor('#334155')
          .width(28)
          .height(30)
          .margin({ left: 6 })
          .textAlign(TextAlign.Center)
          .borderRadius(9)
          .backgroundColor('#FFFFFF')
          .border({ width: 1, color: '#1F0F172A' })
          .gesture(
            PanGesture({ direction: PanDirection.Vertical })
              .onActionStart(() => {
                this.bottomBarDragStartOffsetY = this.bottomBarOffsetY;
              })
              .onActionUpdate((event: GestureEvent) => {
                const next = Math.round(this.bottomBarDragStartOffsetY - event.offsetY);
                this.bottomBarOffsetY = Math.max(0, Math.min(240, next));
              })
              .onActionEnd(() => {
                PreferencesUtil.put(BOTTOM_SHORTCUT_BAR_OFFSET_Y_PREF_KEY, this.bottomBarOffsetY).catch(() => {});
              })
          )

        Scroll() {
          Row({ space: 6 }) {
            // 粘滞修饰键（点击锁存，下一次按键自动合并发送后释放）
            this.StickyModifierChip('Ctrl', this.stickyCtrl, () => { this.stickyCtrl = !this.stickyCtrl; })
            this.StickyModifierChip('Alt', this.stickyAlt, () => { this.stickyAlt = !this.stickyAlt; })
            this.StickyModifierChip('Shift', this.stickyShift, () => { this.stickyShift = !this.stickyShift; })
            this.StickyModifierChip('Win', this.stickyWin, () => { this.stickyWin = !this.stickyWin; })

            ForEach(BOTTOM_SHORTCUT_PRESETS, (preset: BottomShortcutPreset) => {
              Text(preset.label)
                .fontSize(12)
                .fontWeight(FontWeight.Medium)
                .fontColor('#1E293B')
                .height(30)
                .padding({ left: 10, right: 10 })
                .textAlign(TextAlign.Center)
                .borderRadius(9)
                .backgroundColor('#FFFFFF')
                .border({ width: 1, color: '#1F0F172A' })
                .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.92 })
                .onClick(() => {
                  this.sendKeysWithStickyModifiers(preset.keys);
                })
            }, (preset: BottomShortcutPreset) => preset.label)

            ForEach(this.shortcutManager.getShortcuts(), (shortcut: Shortcut) => {
              Row({ space: 3 }) {
                if (shortcut.icon) {
                  Text(shortcut.icon)
                    .fontSize(11)
                }
                Text(shortcut.name)
                  .fontSize(12)
                  .fontWeight(FontWeight.Medium)
                  .fontColor('#1E293B')
              }
              .height(30)
              .padding({ left: 10, right: 10 })
              .alignItems(VerticalAlign.Center)
              .borderRadius(9)
              .backgroundColor('#FFFFFF')
              .border({ width: 1, color: '#1F0F172A' })
              .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.92 })
              .onClick(() => {
                if (this.stickyCtrl || this.stickyAlt || this.stickyShift || this.stickyWin) {
                  if (shortcut.keySequence && shortcut.keySequence.length > 0) {
                    const extraMods: number[] = [];
                    if (this.stickyCtrl) extraMods.push(VirtualKey.VK_CONTROL);
                    if (this.stickyAlt) extraMods.push(VirtualKey.VK_MENU);
                    if (this.stickyShift) extraMods.push(0x10);
                    if (this.stickyWin) extraMods.push(VirtualKey.VK_LWIN);
                    const mergedSeq: number[][] = shortcut.keySequence.map((step: number[], idx: number) => {
                      if (idx !== 0) return step;
                      const first = extraMods.filter((m: number) => !step.includes(m));
                      return first.concat(step);
                    });
                    const session = this.viewModel.getSession();
                    if (session) {
                      sendShortcutKeys((keys: number[]) => session.sendKeys(keys), shortcut.keys, mergedSeq);
                    }
                    this.clearStickyModifiers();
                  } else {
                    this.sendKeysWithStickyModifiers(shortcut.keys);
                  }
                } else {
                  this.sendShortcut(shortcut);
                }
              })
            }, (shortcut: Shortcut) => shortcut.id)

            // 用户自定义快捷键（长按删除）
            ForEach(this.customBottomShortcuts, (custom: CustomBottomShortcut) => {
              Text(custom.label)
                .fontSize(12)
                .fontWeight(FontWeight.Medium)
                .fontColor('#1D4ED8')
                .height(30)
                .padding({ left: 10, right: 10 })
                .textAlign(TextAlign.Center)
                .borderRadius(9)
                .backgroundColor('#EFF6FF')
                .border({ width: 1, color: '#522563EB' })
                .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.92 })
                .onClick(() => {
                  this.sendKeysWithStickyModifiers(custom.keys);
                })
                .gesture(
                  LongPressGesture({ repeat: false })
                    .onAction(() => {
                      this.deleteCustomBottomShortcut(custom.id);
                    })
                )
            }, (custom: CustomBottomShortcut) => custom.id)

            // + 添加自定义快捷键
            Text('+')
              .fontSize(15)
              .fontWeight(FontWeight.Bold)
              .fontColor('#334155')
              .width(30)
              .height(30)
              .textAlign(TextAlign.Center)
              .borderRadius(9)
              .backgroundColor('#FFFFFF')
              .border({ width: 1, color: '#1F0F172A' })
              .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.92 })
              .onClick(() => {
                this.openAddBottomShortcutDialog();
              })

            Text('⋯')
              .fontSize(13)
              .fontWeight(FontWeight.Bold)
              .fontColor('#334155')
              .width(30)
              .height(30)
              .textAlign(TextAlign.Center)
              .borderRadius(9)
              .backgroundColor('#FFFFFF')
              .border({ width: 1, color: '#1F0F172A' })
              .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.92 })
              .onClick(() => {
                this.clearStickyModifiers();
                this.showShortcutEditor();
              })

            // 折叠为底部胶囊 ⌄
            Text('⌄')
              .fontSize(14)
              .fontWeight(FontWeight.Bold)
              .fontColor('#334155')
              .width(30)
              .height(30)
              .textAlign(TextAlign.Center)
              .borderRadius(9)
              .backgroundColor('#FFFFFF')
              .border({ width: 1, color: '#1F0F172A' })
              .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.92 })
              .onClick(() => {
                this.clearStickyModifiers();
                this.bottomBarCollapsed = true;
              })
          }
          .justifyContent(FlexAlign.Center)
          .constraintSize({ minWidth: '100%' })
          .padding({ left: 8, right: 10, top: 6, bottom: 6 })
        }
        .scrollable(ScrollDirection.Horizontal)
        .scrollBar(BarState.Off)
        .layoutWeight(1)
      }
      .width('100%')
      .padding({ bottom: Math.max(0, this.bottomBarOffsetY) })
      .backgroundColor('#F4F5F7FB')
      .border({ width: { top: 1 }, color: '#1A0F172A' })
      .hitTestBehavior(HitTestMode.Block)
    }
  }

  @Builder
  StickyModifierChip(label: string, active: boolean, onTap: () => void) {
    Text(label)
      .fontSize(11.5)
      .fontWeight(active ? FontWeight.Bold : FontWeight.Medium)
      .fontColor(active ? '#FFFFFF' : '#1E293B')
      .height(30)
      .padding({ left: 9, right: 9 })
      .textAlign(TextAlign.Center)
      .borderRadius(9)
      .backgroundColor(active ? '#2563EB' : '#FFFFFF')
      .border({ width: 1, color: active ? '#1D4ED8' : '#1F0F172A' })
      .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.92 })
      .onClick(() => {
        onTap();
      })
  }

  @SuppressWarnings({ rules: [SuppressWarningsType.COMPATIBILITY] })
  @Builder
  KeyboardInputPanel() {
    // 紧贴 IME 上方的浮动工具条：快捷键 + 服务端指令 + 主机键盘
    Column({ space: 0 }) {
      // 横向滚动工具条
      Scroll() {
        Row({ space: 6 }) {
          // ── 键盘指示 + 串流菜单 + 锁定开关 + 主机键盘 ──
          Image($r('app.media.ic_keyboard'))
            .width(17)
            .height(17)
            .fillColor('#D0FFFFFF')

          Button('≡ 菜单')
            .fontSize(11.5)
            .fontColor('#F0F4FF')
            .backgroundColor('#222C3E')
            .border({ width: 1, color: '#3A4A63' })
            .height(28)
            .borderRadius(9)
            .padding({ left: 10, right: 10 })
            .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.9 })
            .onClick(() => {
              this.imePanelLocked = false;
              this.imeManager.setLocked(false);
              this.imeManager.hide();
              this.showStreamMenu();
            })

          Button(this.imePanelLocked ? '🔓 解锁' : '🔒 锁定')
            .fontSize(11.5)
            .fontColor(this.imePanelLocked ? '#FFFFFF' : '#B1BDD1')
            .backgroundColor(this.imePanelLocked ? '#3261E7' : '#222C3E')
            .border({ width: 1, color: this.imePanelLocked ? '#6694B7FF' : '#3A4A63' })
            .height(28)
            .borderRadius(9)
            .padding({ left: 10, right: 10 })
            .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.9 })
            .onClick(() => {
              this.imePanelLocked = !this.imePanelLocked;
              this.imeManager.setLocked(this.imePanelLocked);
            })

          Button('主机键盘')
            .fontSize(11.5)
            .fontColor('#FFFFFF')
            .backgroundColor('#3261E7')
            .height(28)
            .borderRadius(9)
            .padding({ left: 10, right: 10 })
            .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.9 })
            .onClick(() => {
              this.viewModel.getSession()?.sendKeys([VirtualKey.VK_LWIN, VirtualKey.VK_CONTROL, VirtualKey.VK_O]);
              this.imeManager.hide();
            })

          // ── 切换到虚拟键盘 ──
          Button('虚拟键盘')
            .fontSize(11.5)
            .fontColor('#94B7FF')
            .backgroundColor('#20365A')
            .border({ width: 1, color: '#4494B7FF' })
            .height(28)
            .borderRadius(9)
            .padding({ left: 10, right: 10 })
            .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.9 })
            .onClick(() => {
              this.imeManager.hide();
              this.showVirtualKeyboard = true;
            })

          Divider()
            .vertical(true)
            .height(16)
            .color('#33FFFFFF')
            .strokeWidth(1)

          // ── 快捷键按钮（与菜单卡片中 ShortcutPill 一致的颜色方案）──
          ForEach(this.shortcutManager.getShortcuts(), (shortcut: Shortcut) => {
            Row() {
              if (shortcut.icon) {
                Text(shortcut.icon)
                  .fontSize(11)
                  .margin({ right: 3 })
              }
              Text(shortcut.name)
                .fontSize(11)
                .fontColor('#F0FFFFFF')
            }
            .padding({ left: 10, right: 10, top: 4, bottom: 4 })
            .backgroundColor(`#50${(shortcut.color || '#9DABB2').replace('#', '')}`)
            .border({ width: 1, color: `#80${(shortcut.color || '#9DABB2').replace('#', '')}` })
            .borderRadius(13)
            .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.9 })
            .onClick(() => {
              this.sendShortcut(shortcut);
            })
          }, (shortcut: Shortcut) => shortcut.id)

          // ── 服务端指令按钮 ──
          if (this.cmdList.length > 0) {
            Divider()
              .vertical(true)
              .height(16)
              .color('#33FFFFFF')
              .strokeWidth(1)

            ForEach(this.cmdList, (cmd: SuperCmd) => {
              Row() {
                Image($r('app.media.ic_lightning'))
                  .width(11)
                  .height(11)
                  .fillColor('#F0FFFFFF')
                  .margin({ right: 3 })
                Text(cmd.name)
                  .fontSize(11)
                  .fontColor('#F0FFFFFF')
              }
              .padding({ left: 10, right: 10, top: 4, bottom: 4 })
              .backgroundColor('#50D97706')
              .border({ width: 1, color: '#80D97706' })
              .borderRadius(13)
              .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.9 })
              .onClick(() => {
                this.sendSuperCmd(cmd.id);
              })
            }, (cmd: SuperCmd) => cmd.id)
          }
        }
      }
      .scrollable(ScrollDirection.Horizontal)
      .scrollBar(BarState.Off)
      .layoutWeight(1)
      .align(Alignment.Start)
      .padding({ left: 14, right: 16 })
      .fadingEdge(true, { fadingEdgeLength: LengthMetrics.vp(20) })
    }
    .direction(Direction.Ltr)
    .width('100%')
    .height(44)
    .backgroundColor('#F0181F2E')
    .backdropBlur(36)
    .border({ width: { top: 1 }, color: '#2C374B' })
    .borderRadius({ topLeft: 16, topRight: 16 })
    .shadow({ radius: 14, color: '#44050913', offsetY: -2 })
    .position({ left: 0, bottom: Math.max(56, this.keyboardHeight) })

    // 右上角关闭按钮（悬浮在工具条上方）
    Text('✕')
      .fontSize(13)
      .fontColor('#B1BDD1')
      .width(26)
      .height(26)
      .textAlign(TextAlign.Center)
      .borderRadius(9)
      .backgroundColor('#E6181F2E')
      .border({ width: 1, color: '#2C374B' })
      .backdropBlur(20)
      .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.85 })
      .onClick(() => {
        this.imeManager.hide();
      })
      .position({ right: 8, bottom: Math.max(56, this.keyboardHeight) + 48 })

    // 锁定按钮（紧邻 ✕ 左侧）：开启后点击其他区域不会收回 IME / 工具条；✕ 仍可关闭
    Text(this.imePanelLocked ? '🔒' : '🔓')
      .fontSize(12)
      .fontColor(this.imePanelLocked ? '#94B7FF' : '#B1BDD1')
      .width(26)
      .height(26)
      .textAlign(TextAlign.Center)
      .borderRadius(9)
      .backgroundColor(this.imePanelLocked ? '#E620365A' : '#E6181F2E')
      .border({ width: 1, color: this.imePanelLocked ? '#6694B7FF' : '#2C374B' })
      .backdropBlur(20)
      .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.85 })
      .onClick(() => {
        this.imePanelLocked = !this.imePanelLocked;
        this.imeManager.setLocked(this.imePanelLocked);
      })
      .position({ right: 40, bottom: Math.max(56, this.keyboardHeight) + 48 })
  }

  @Builder
  ConnectionWarningOverlay() {
    Row({ space: 8 }) {
      Text('⚠')
        .fontSize(15)
        .fontColor('#FFC97E')
      Text(this.viewModel.streamConfig && this.viewModel.streamConfig.bitrate > 5000
        ? '网速慢，请尝试降低码率或使用有线连接'
        : '网络连接不稳定')
        .fontSize(13)
        .fontColor('#F0F4FF')
    }
    .padding({ left: 16, right: 16, top: 10, bottom: 10 })
    .borderRadius(16)
    .backgroundColor('#F0181F2E')
    .backdropBlur(30)
    .border({ width: 1, color: '#2C374B' })
    .shadow({ radius: 14, color: '#44050913', offsetY: 4 })
    .hitTestBehavior(HitTestMode.None)
    .transition(TransitionEffect.OPACITY.animation({ duration: 300 }))
  }

  @Builder
  ConnectingOverlay() {
    Stack() {
      // 1) 海报背景层：优先 app 封面；从 PcCard 直接串流时 fallback 到 PcView 背景壁纸；都没有就纯黑
      if (this.posterPath.length > 0) {
        Image(`file://${this.posterPath}`)
          .width('100%')
          .height('100%')
          .objectFit(ImageFit.Cover)
          .blur(40)
          .opacity(0.55)
      } else if (this.globalBgUrl.length > 0) {
        Image(this.globalBgUrl)
          .width('100%')
          .height('100%')
          .objectFit(ImageFit.Cover)
          .blur(40)
          .opacity(0.45)
      }
      // 2) 渐变暗化层（顶部和底部更暗，居中信息可读性更高）
      Column()
        .width('100%')
        .height('100%')
        .linearGradient({
          angle: 180,
          colors: [
            ['rgba(0,0,0,0.85)', 0.0],
            ['rgba(0,0,0,0.55)', 0.5],
            ['rgba(0,0,0,0.92)', 1.0]
          ]
        })

      // 3) 信息层
      Column() {
        // 应用名（如果有）
        if (this.appName.length > 0) {
          Text(this.appName)
            .fontSize(20)
            .fontWeight(FontWeight.Medium)
            .fontColor('#FFFFFFFF')
            .maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis })
            .margin({ bottom: 32 })
            .constraintSize({ maxWidth: 360 })
            .textAlign(TextAlign.Center)
        }

        LoadingProgress()
          .width(48)
          .height(48)
          .color(Color.White)

        Text(this.viewModel.connectionStageText || '正在连接...')
          .fontSize(14)
          .fontColor('#E0FFFFFF')
          .margin({ top: 16 })
          .textAlign(TextAlign.Center)
          .transition(TransitionEffect.OPACITY.animation({ duration: 200 }))

        // 小课堂提示（仅在有 tip 时显示，控制最大宽度）
        if (this.connectingTip.length > 0) {
          Text(this.connectingTip)
            .fontSize(12)
            .fontColor('#99FFFFFF')
            .margin({ top: 28 })
            .padding({ left: 28, right: 28 })
            .textAlign(TextAlign.Center)
            .maxLines(3)
            .textOverflow({ overflow: TextOverflow.Ellipsis })
            .constraintSize({ maxWidth: 460 })
            .lineHeight(18)
        }
      }
      .width('100%')
      .height('100%')
      .justifyContent(FlexAlign.Center)
      .alignItems(HorizontalAlign.Center)
    }
    .width('100%')
    .height('100%')
    // 淡出 + 轻微放大消失，让"已连接 → 首帧"之间不再瞬间黑切。
    // 进入时用瞬时显现（appear: identity），离开时 320ms ease-out 淡到 0 + scale 1.04
    .transition(TransitionEffect.asymmetric(
      TransitionEffect.IDENTITY,
      TransitionEffect.OPACITY.combine(
        TransitionEffect.scale({ x: 1.04, y: 1.04 })
      ).animation({ duration: 320, curve: Curve.EaseOut })
    ))
  }

  @Builder
  ErrorOverlay() {
    Column({ space: 12 }) {
      Row({ space: 8 }) {
        Text('✕')
          .fontSize(15)
          .fontColor('#FF949A')
        Text(this.viewModel.errorMessage)
          .fontSize(13)
          .fontColor('#F0F4FF')
          .constraintSize({ maxWidth: 280 })
          .maxLines(3)
          .textOverflow({ overflow: TextOverflow.Ellipsis })
      }

      Text('返回')
        .fontSize(12.5)
        .fontWeight(FontWeight.Medium)
        .fontColor('#F0F4FF')
        .padding({ left: 20, right: 20, top: 7, bottom: 7 })
        .borderRadius(10)
        .backgroundColor('#222C3E')
        .border({ width: 1, color: '#2C374B' })
        .onClick(() => {
          AppNav.pop();
        })
    }
    .padding({ left: 20, right: 20, top: 14, bottom: 14 })
    .borderRadius(16)
    .backgroundColor('#F0181F2E')
    .backdropBlur(30)
    .border({ width: 1, color: '#2C374B' })
    .shadow({ radius: 14, color: '#44050913', offsetY: 4 })
    .transition(TransitionEffect.OPACITY.animation({ duration: 300 }))
  }
}

@Builder
export function StreamPageBuilder() {
  StreamPage()
}
