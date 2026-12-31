/*
 * PiuLink for HarmonyOS
 * UU-style Right-Half 3D Camera Look Zone overlay.
 * Placed underneath virtual buttons in z-order so right-side buttons stay
 * clickable while swiping open space smoothly rotates the 3D camera.
 * Supports free look, MMO right-drag, left-drag, sensitivity (0.3x - 3.0x),
 * invert X/Y, customizable position/size, and independent multi-touch.
 */
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { BUTTON_LEFT, BUTTON_RIGHT } from '../service/streaming/MoonBridge';

export type CameraLookMode = 'free' | 'right_drag' | 'left_drag';

export const CAMERA_LOOK_ZONE_PREF_KEY = 'piulink.cameraLookZone.config';
export const CAMERA_LOOK_ZONE_VISIBLE_PREF_KEY = 'piulink.cameraLookZone.visible';

const MIN_SENSITIVITY = 0.3;
const MAX_SENSITIVITY = 3.0;
const BASE_MOUSE_GAIN = 1.6;
const MIN_ZONE_RATIO = 0.2;
const MAX_ZONE_RATIO = 1.0;

export interface CameraLookZoneConfig {
  /** Normalized left edge (0.0 - 0.8), default 0.5 (right half). */
  leftRatio: number;
  /** Normalized top edge (0.0 - 0.8), default 0.0. */
  topRatio: number;
  /** Normalized width (0.2 - 1.0), default 0.5 (right half). */
  widthRatio: number;
  /** Normalized height (0.2 - 1.0), default 1.0. */
  heightRatio: number;
  /** Camera look mode: free (FPS/TPS), right_drag (MMO RMB), left_drag (LMB). */
  mode: CameraLookMode;
  /** Sensitivity multiplier (0.3 - 3.0). */
  sensitivity: number;
  /** Invert horizontal camera rotation. */
  invertX: boolean;
  /** Invert vertical camera rotation. */
  invertY: boolean;
}

export function defaultCameraLookZoneConfig(): CameraLookZoneConfig {
  return {
    leftRatio: 0.5,
    topRatio: 0.0,
    widthRatio: 0.5,
    heightRatio: 1.0,
    mode: 'free',
    sensitivity: 1.2,
    invertX: false,
    invertY: false,
  };
}

export function cameraLookModeLabel(mode: CameraLookMode): string {
  if (mode === 'right_drag') return '右键旋转';
  if (mode === 'left_drag') return '左键旋转';
  return '自由视角';
}

function clamp(value: number, min: number, max: number): number {
  if (value < min) return min;
  if (value > max) return max;
  return value;
}

function roundTo2(value: number): number {
  return Math.round(value * 100) / 100;
}

function parseMode(raw?: string): CameraLookMode {
  if (raw === 'right_drag' || raw === 'left_drag' || raw === 'free') {
    return raw;
  }
  return 'free';
}

export function normalizeCameraLookZoneConfig(raw?: Partial<CameraLookZoneConfig>): CameraLookZoneConfig {
  const def = defaultCameraLookZoneConfig();
  const widthRatio = typeof raw?.widthRatio === 'number' && Number.isFinite(raw.widthRatio)
    ? roundTo2(clamp(raw.widthRatio, MIN_ZONE_RATIO, MAX_ZONE_RATIO))
    : def.widthRatio;
  const heightRatio = typeof raw?.heightRatio === 'number' && Number.isFinite(raw.heightRatio)
    ? roundTo2(clamp(raw.heightRatio, MIN_ZONE_RATIO, MAX_ZONE_RATIO))
    : def.heightRatio;
  const maxLeft = Math.max(0, roundTo2(1 - widthRatio));
  const maxTop = Math.max(0, roundTo2(1 - heightRatio));
  const leftRatio = typeof raw?.leftRatio === 'number' && Number.isFinite(raw.leftRatio)
    ? roundTo2(clamp(raw.leftRatio, 0, maxLeft))
    : clamp(def.leftRatio, 0, maxLeft);
  const topRatio = typeof raw?.topRatio === 'number' && Number.isFinite(raw.topRatio)
    ? roundTo2(clamp(raw.topRatio, 0, maxTop))
    : clamp(def.topRatio, 0, maxTop);
  const sensitivity = typeof raw?.sensitivity === 'number' && Number.isFinite(raw.sensitivity)
    ? Math.round(clamp(raw.sensitivity, MIN_SENSITIVITY, MAX_SENSITIVITY) * 10) / 10
    : def.sensitivity;
  return {
    leftRatio,
    topRatio,
    widthRatio,
    heightRatio,
    mode: parseMode(raw?.mode),
    sensitivity,
    invertX: Boolean(raw?.invertX),
    invertY: Boolean(raw?.invertY),
  };
}

export async function loadCameraLookZoneConfig(): Promise<CameraLookZoneConfig> {
  try {
    const raw = await PreferencesUtil.get<string>(CAMERA_LOOK_ZONE_PREF_KEY, '');
    if (!raw || raw.trim().length === 0) return defaultCameraLookZoneConfig();
    const parsed = JSON.parse(raw) as Partial<CameraLookZoneConfig>;
    return normalizeCameraLookZoneConfig(parsed);
  } catch {
    return defaultCameraLookZoneConfig();
  }
}

export async function saveCameraLookZoneConfig(config: CameraLookZoneConfig): Promise<void> {
  const safe = normalizeCameraLookZoneConfig(config);
  await PreferencesUtil.put(CAMERA_LOOK_ZONE_PREF_KEY, JSON.stringify(safe));
}

@Component
export struct RightCameraLookZone {
  @Prop @Watch('onEditModeChanged') editMode: boolean = false;
  @Prop @Watch('onInputEnabledChanged') inputEnabled: boolean = true;
  @Prop @Watch('onConfigPropChanged') config: CameraLookZoneConfig = defaultCameraLookZoneConfig();
  onMouseMove: (dx: number, dy: number) => void = () => {};
  onMouseButton: (button: number, isDown: boolean) => void = () => {};
  onConfigChange: (config: CameraLookZoneConfig) => void = () => {};
  onExitEditMode: () => void = () => {};

  @State private isSwiping: boolean = false;
  @State private containerWidthVp: number = 0;
  @State private containerHeightVp: number = 0;

  @State private draftLeftRatio: number = 0.5;
  @State private draftTopRatio: number = 0.0;
  @State private draftWidthRatio: number = 0.5;
  @State private draftHeightRatio: number = 1.0;
  @State private draftMode: CameraLookMode = 'free';
  @State private draftSensitivity: number = 1.2;
  @State private draftInvertX: boolean = false;
  @State private draftInvertY: boolean = false;

  // Multi-touch independent pointer tracking (separate from WASD joystick)
  private activePointerId: number = -1;
  private lastWindowX: number = 0;
  private lastWindowY: number = 0;
  private accumX: number = 0;
  private accumY: number = 0;
  private heldMouseButton: number = 0;

  // Edit mode drag / resize tracking
  private editPointerId: number = -1;
  private editAction: 'none' | 'move' | 'resize' = 'none';
  private editStartX: number = 0;
  private editStartY: number = 0;
  private editOriginLeft: number = 0.5;
  private editOriginTop: number = 0.0;
  private editOriginWidth: number = 0.5;
  private editOriginHeight: number = 1.0;

  aboutToAppear(): void {
    this.syncDraftFromConfig();
  }

  aboutToDisappear(): void {
    this.releaseActiveSwipe();
  }

  private onEditModeChanged(): void {
    this.releaseActiveSwipe();
    this.resetEditGesture();
    if (this.editMode) {
      this.syncDraftFromConfig();
    }
  }

  private onInputEnabledChanged(): void {
    if (!this.inputEnabled) {
      this.releaseActiveSwipe();
    }
  }

  private onConfigPropChanged(): void {
    if (!this.editMode) {
      this.syncDraftFromConfig();
    }
  }

  private syncDraftFromConfig(): void {
    const safe = normalizeCameraLookZoneConfig(this.config);
    this.draftLeftRatio = safe.leftRatio;
    this.draftTopRatio = safe.topRatio;
    this.draftWidthRatio = safe.widthRatio;
    this.draftHeightRatio = safe.heightRatio;
    this.draftMode = safe.mode;
    this.draftSensitivity = safe.sensitivity;
    this.draftInvertX = safe.invertX;
    this.draftInvertY = safe.invertY;
  }

  private currentLeftRatio(): number {
    return this.editMode ? this.draftLeftRatio : this.config.leftRatio;
  }

  private currentTopRatio(): number {
    return this.editMode ? this.draftTopRatio : this.config.topRatio;
  }

  private currentWidthRatio(): number {
    return this.editMode ? this.draftWidthRatio : this.config.widthRatio;
  }

  private currentHeightRatio(): number {
    return this.editMode ? this.draftHeightRatio : this.config.heightRatio;
  }

  private currentMode(): CameraLookMode {
    return this.editMode ? this.draftMode : this.config.mode;
  }

  private releaseActiveSwipe(): void {
    if (this.heldMouseButton !== 0) {
      const btn = this.heldMouseButton;
      this.heldMouseButton = 0;
      this.onMouseButton(btn, false);
    }
    this.activePointerId = -1;
    this.accumX = 0;
    this.accumY = 0;
    this.isSwiping = false;
  }

  private resetEditGesture(): void {
    this.editPointerId = -1;
    this.editAction = 'none';
  }

  private handleLookTouch(event: TouchEvent): void {
    if (this.editMode) {
      this.handleEditDrag(event, 'move');
      return;
    }
    if (!this.inputEnabled) {
      this.releaseActiveSwipe();
      return;
    }
    const changed = event.changedTouches;
    if (!changed || changed.length === 0) return;

    if (event.type === TouchType.Down && this.activePointerId === -1) {
      const t = changed[0];
      this.activePointerId = t.id;
      this.lastWindowX = t.windowX;
      this.lastWindowY = t.windowY;
      this.accumX = 0;
      this.accumY = 0;
      this.isSwiping = true;
      const mode = this.config.mode;
      if (mode === 'right_drag') {
        this.heldMouseButton = BUTTON_RIGHT;
        this.onMouseButton(BUTTON_RIGHT, true);
      } else if (mode === 'left_drag') {
        this.heldMouseButton = BUTTON_LEFT;
        this.onMouseButton(BUTTON_LEFT, true);
      }
      return;
    }

    if (event.type === TouchType.Move) {
      const active = changed.find((t: TouchObject) => t.id === this.activePointerId);
      if (!active) return;
      const rawDx = active.windowX - this.lastWindowX;
      const rawDy = active.windowY - this.lastWindowY;
      this.lastWindowX = active.windowX;
      this.lastWindowY = active.windowY;

      const gain = BASE_MOUSE_GAIN * clamp(this.config.sensitivity, MIN_SENSITIVITY, MAX_SENSITIVITY);
      const signX = this.config.invertX ? -1 : 1;
      const signY = this.config.invertY ? -1 : 1;
      this.accumX += rawDx * gain * signX;
      this.accumY += rawDy * gain * signY;

      const sendDx = Math.trunc(this.accumX);
      const sendDy = Math.trunc(this.accumY);
      if (sendDx !== 0 || sendDy !== 0) {
        this.accumX -= sendDx;
        this.accumY -= sendDy;
        this.onMouseMove(sendDx, sendDy);
      }
      return;
    }

    if (event.type === TouchType.Up || event.type === TouchType.Cancel) {
      const ended = changed.find((t: TouchObject) => t.id === this.activePointerId);
      if (ended || event.type === TouchType.Cancel) {
        this.releaseActiveSwipe();
      }
    }
  }

  private handleEditDrag(event: TouchEvent, action: 'move' | 'resize'): void {
    const changed = event.changedTouches;
    if (!changed || changed.length === 0) return;

    if (event.type === TouchType.Down) {
      if (this.editPointerId !== -1) return;
      const t = changed[0];
      this.editPointerId = t.id;
      this.editAction = action;
      this.editStartX = t.windowX;
      this.editStartY = t.windowY;
      this.editOriginLeft = this.draftLeftRatio;
      this.editOriginTop = this.draftTopRatio;
      this.editOriginWidth = this.draftWidthRatio;
      this.editOriginHeight = this.draftHeightRatio;
      return;
    }

    const active = changed.find((t: TouchObject) => t.id === this.editPointerId);
    if (!active) return;

    if (event.type === TouchType.Move) {
      const w = this.containerWidthVp > 0 ? this.containerWidthVp : 800;
      const h = this.containerHeightVp > 0 ? this.containerHeightVp : 450;
      const dxRatio = (active.windowX - this.editStartX) / w;
      const dyRatio = (active.windowY - this.editStartY) / h;

      if (this.editAction === 'move') {
        const maxLeft = Math.max(0, 1 - this.draftWidthRatio);
        const maxTop = Math.max(0, 1 - this.draftHeightRatio);
        this.draftLeftRatio = roundTo2(clamp(this.editOriginLeft + dxRatio, 0, maxLeft));
        this.draftTopRatio = roundTo2(clamp(this.editOriginTop + dyRatio, 0, maxTop));
      } else if (this.editAction === 'resize') {
        const maxW = Math.max(MIN_ZONE_RATIO, 1 - this.draftLeftRatio);
        const maxH = Math.max(MIN_ZONE_RATIO, 1 - this.draftTopRatio);
        this.draftWidthRatio = roundTo2(clamp(this.editOriginWidth + dxRatio, MIN_ZONE_RATIO, maxW));
        this.draftHeightRatio = roundTo2(clamp(this.editOriginHeight + dyRatio, MIN_ZONE_RATIO, maxH));
      }
      return;
    }

    if (event.type === TouchType.Up || event.type === TouchType.Cancel) {
      this.resetEditGesture();
      this.emitDraftConfig();
    }
  }

  private emitDraftConfig(): void {
    const next = normalizeCameraLookZoneConfig({
      leftRatio: this.draftLeftRatio,
      topRatio: this.draftTopRatio,
      widthRatio: this.draftWidthRatio,
      heightRatio: this.draftHeightRatio,
      mode: this.draftMode,
      sensitivity: this.draftSensitivity,
      invertX: this.draftInvertX,
      invertY: this.draftInvertY,
    });
    this.draftLeftRatio = next.leftRatio;
    this.draftTopRatio = next.topRatio;
    this.draftWidthRatio = next.widthRatio;
    this.draftHeightRatio = next.heightRatio;
    this.draftMode = next.mode;
    this.draftSensitivity = next.sensitivity;
    this.draftInvertX = next.invertX;
    this.draftInvertY = next.invertY;
    this.onConfigChange(next);
  }

  private resetDraftConfig(): void {
    const def = defaultCameraLookZoneConfig();
    this.draftLeftRatio = def.leftRatio;
    this.draftTopRatio = def.topRatio;
    this.draftWidthRatio = def.widthRatio;
    this.draftHeightRatio = def.heightRatio;
    this.draftMode = def.mode;
    this.draftSensitivity = def.sensitivity;
    this.draftInvertX = def.invertX;
    this.draftInvertY = def.invertY;
    this.emitDraftConfig();
  }

  private adjustSensitivity(delta: number): void {
    this.draftSensitivity = Math.round(clamp(this.draftSensitivity + delta, MIN_SENSITIVITY, MAX_SENSITIVITY) * 10) / 10;
    this.emitDraftConfig();
  }

  private applyQuickRect(leftRatio: number, topRatio: number, widthRatio: number, heightRatio: number): void {
    this.draftLeftRatio = leftRatio;
    this.draftTopRatio = topRatio;
    this.draftWidthRatio = widthRatio;
    this.draftHeightRatio = heightRatio;
    this.emitDraftConfig();
  }

  @Builder
  private ModeChip(mode: CameraLookMode, label: string) {
    Text(label)
      .fontSize(11)
      .fontWeight(this.draftMode === mode ? FontWeight.Bold : FontWeight.Medium)
      .fontColor(this.draftMode === mode ? '#0E1726' : '#C6D4E8')
      .textAlign(TextAlign.Center)
      .layoutWeight(1)
      .height(28)
      .borderRadius(8)
      .backgroundColor(this.draftMode === mode ? '#7BB5FF' : '#222C3E')
      .onClick(() => {
        this.draftMode = mode;
        this.emitDraftConfig();
      })
  }

  @Builder
  private ToggleChip(label: string, active: boolean, onToggle: () => void) {
    Text(label)
      .fontSize(11)
      .fontWeight(active ? FontWeight.Bold : FontWeight.Medium)
      .fontColor(active ? '#0E1726' : '#B1BDD1')
      .padding({ left: 10, right: 10, top: 5, bottom: 5 })
      .borderRadius(8)
      .backgroundColor(active ? '#7BB5FF' : '#222C3E')
      .onClick(() => {
        onToggle();
      })
  }

  @Builder
  private EditToolbar() {
    Column({ space: 8 }) {
      Row({ space: 8 }) {
        Text('3D 视角滑动区')
          .fontSize(13)
          .fontWeight(FontWeight.Medium)
          .fontColor('#FFFFFF')
        Text('拖动区域移位 · 右下角缩放')
          .fontSize(11)
          .fontColor('#99FFFFFF')
        Blank()
        Button('重置')
          .height(28)
          .fontSize(12)
          .padding({ left: 10, right: 10 })
          .backgroundColor('#222C3E')
          .fontColor('#B1BDD1')
          .borderRadius(8)
          .onClick(() => {
            this.resetDraftConfig();
          })
        Button('完成')
          .height(28)
          .fontSize(12)
          .padding({ left: 12, right: 12 })
          .backgroundColor('#3261E7')
          .fontColor('#FFFFFF')
          .borderRadius(8)
          .onClick(() => {
            this.emitDraftConfig();
            this.onExitEditMode();
          })
      }
      .width('100%')

      // Mode selection: Free / Right-Drag / Left-Drag
      Row({ space: 6 }) {
        this.ModeChip('free', '自由视角')
        this.ModeChip('right_drag', '右键旋转')
        this.ModeChip('left_drag', '左键旋转')
      }
      .width('100%')

      // Sensitivity slider (0.3x - 3.0x)
      Row({ space: 8 }) {
        Text('灵敏')
          .fontSize(11)
          .fontColor('#B1BDD1')
          .width(28)
        Button('-')
          .width(26).height(26).padding(0).fontSize(14)
          .backgroundColor('#222C3E')
          .fontColor('#F0F4FF')
          .onClick(() => { this.adjustSensitivity(-0.1); })
        Slider({
          value: Math.round(this.draftSensitivity * 10),
          min: 3,
          max: 30,
          step: 1,
          style: SliderStyle.OutSet
        })
          .layoutWeight(1)
          .selectedColor('#3261E7')
          .trackColor('#2C374B')
          .onChange((value: number) => {
            this.draftSensitivity = Math.round(clamp(Math.round(value) / 10, MIN_SENSITIVITY, MAX_SENSITIVITY) * 10) / 10;
            this.emitDraftConfig();
          })
        Button('+')
          .width(26).height(26).padding(0).fontSize(14)
          .backgroundColor('#222C3E')
          .fontColor('#F0F4FF')
          .onClick(() => { this.adjustSensitivity(0.1); })
        Text(`${this.draftSensitivity.toFixed(1)}x`)
          .fontSize(11)
          .fontColor('#94B7FF')
          .width(36)
          .textAlign(TextAlign.End)
      }
      .width('100%')

      // Invert X/Y + quick area presets
      Row({ space: 6 }) {
        this.ToggleChip('反转 X', this.draftInvertX, () => {
          this.draftInvertX = !this.draftInvertX;
          this.emitDraftConfig();
        })
        this.ToggleChip('反转 Y', this.draftInvertY, () => {
          this.draftInvertY = !this.draftInvertY;
          this.emitDraftConfig();
        })
        Blank()
        this.ToggleChip('右半屏', this.draftLeftRatio === 0.5 && this.draftWidthRatio === 0.5 && this.draftHeightRatio === 1.0, () => {
          this.applyQuickRect(0.5, 0.0, 0.5, 1.0);
        })
        this.ToggleChip('右 60%', this.draftLeftRatio === 0.4 && this.draftWidthRatio === 0.6 && this.draftHeightRatio === 1.0, () => {
          this.applyQuickRect(0.4, 0.0, 0.6, 1.0);
        })
        this.ToggleChip('全屏', this.draftLeftRatio === 0.0 && this.draftWidthRatio === 1.0 && this.draftHeightRatio === 1.0, () => {
          this.applyQuickRect(0.0, 0.0, 1.0, 1.0);
        })
      }
      .width('100%')
    }
    .width('92%')
    .constraintSize({ maxWidth: 460 })
    .padding(14)
    .borderRadius(16)
    .backgroundColor('#F0181F2E')
    .backdropBlur(28)
    .border({ width: 1, color: '#2C374B' })
    .shadow({ radius: 14, color: '#66050913', offsetY: 4 })
    .position({ top: 14, left: '50%' })
    .translate({ x: '-50%' })
    .hitTestBehavior(HitTestMode.Block)
  }

  build() {
    Stack({ alignContent: Alignment.TopStart }) {
      if (this.editMode) {
        Column()
          .width('100%')
          .height('100%')
          .backgroundColor('#33000000')
      }

      // Configurable swipe zone rectangle (underneath virtual buttons in play mode)
      Stack({ alignContent: Alignment.BottomEnd }) {
        if (this.editMode) {
          Column({ space: 4 }) {
            Text(`3D 视角滑动区 · ${cameraLookModeLabel(this.currentMode())}`)
              .fontSize(12)
              .fontWeight(FontWeight.Medium)
              .fontColor('#EAF2FF')
            Text(`${Math.round(this.currentWidthRatio() * 100)}% × ${Math.round(this.currentHeightRatio() * 100)}% · ${this.draftSensitivity.toFixed(1)}x`)
              .fontSize(11)
              .fontColor('#B8D0F5')
          }
          .alignItems(HorizontalAlign.Center)
          .justifyContent(FlexAlign.Center)
          .width('100%')
          .height('100%')

          // Bottom-right resize handle
          Row() {
            Text('◢')
              .fontSize(14)
              .fontColor('#FFFFFF')
          }
          .width(34)
          .height(34)
          .justifyContent(FlexAlign.Center)
          .alignItems(VerticalAlign.Center)
          .borderRadius({ topLeft: 10, bottomRight: 10 })
          .backgroundColor('#CC3261E7')
          .hitTestBehavior(HitTestMode.Block)
          .onTouch((event: TouchEvent) => {
            event.stopPropagation();
            this.handleEditDrag(event, 'resize');
          })
        }
      }
      .width(`${Math.round(this.currentWidthRatio() * 10000) / 100}%`)
      .height(`${Math.round(this.currentHeightRatio() * 10000) / 100}%`)
      .position({
        left: `${Math.round(this.currentLeftRatio() * 10000) / 100}%`,
        top: `${Math.round(this.currentTopRatio() * 10000) / 100}%`,
      })
      .backgroundColor(
        this.editMode
          ? '#383261E7'
          : (this.isSwiping ? '#0A94B7FF' : Color.Transparent)
      )
      .border(
        this.editMode
          ? { width: 2, color: '#CC7BB5FF', style: BorderStyle.Dashed }
          : { width: 0, color: Color.Transparent }
      )
      .borderRadius(this.editMode ? 12 : 0)
      .hitTestBehavior(HitTestMode.Block)
      .onTouch((event: TouchEvent) => {
        if (event.source === SourceType.Mouse) return;
        this.handleLookTouch(event);
      })

      if (this.editMode) {
        this.EditToolbar()
      }
    }
    .width('100%')
    .height('100%')
    .onAreaChange((_oldValue: Area, newValue: Area) => {
      const w = Number(newValue.width);
      const h = Number(newValue.height);
      if (Number.isFinite(w) && w > 0) this.containerWidthVp = w;
      if (Number.isFinite(h) && h > 0) this.containerHeightVp = h;
    })
    .hitTestBehavior(this.editMode ? HitTestMode.Default : HitTestMode.Transparent)
  }
}
