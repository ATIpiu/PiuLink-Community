/*
 * PiuLink for HarmonyOS
 * Lightweight Honor of Kings (王者荣耀) style virtual WASD joystick overlay
 * with drag-to-reposition, scale, opacity, and reset edit mode.
 */
import { PreferencesUtil } from '../utils/PreferencesUtil';

export const WASD_CONFIG_PREF_KEY = 'piulink.virtualWasd.config';

const VK_W = 0x57;
const VK_A = 0x41;
const VK_S = 0x53;
const VK_D = 0x44;

const DEFAULT_BASE_SIZE_VP = 148;
const DEFAULT_KNOB_SIZE_VP = 56;
const MIN_SCALE = 0.6;
const MAX_SCALE = 1.6;
const MIN_OPACITY = 0.25;
const MAX_OPACITY = 1.0;
const DEADZONE_RATIO = 0.16;
const DIRECTION_THRESHOLD = 0.34;

export interface VirtualWasdConfig {
  /** Joystick center X relative to bottom-left corner (vp). */
  leftVp: number;
  /** Joystick center Y distance from bottom edge (vp). */
  bottomVp: number;
  /** Scale multiplier (0.6 - 1.6). */
  scale: number;
  /** Visual opacity (0.25 - 1.0). */
  opacity: number;
}

export function defaultVirtualWasdConfig(): VirtualWasdConfig {
  return {
    leftVp: 36,
    bottomVp: 36,
    scale: 1.0,
    opacity: 0.78,
  };
}

function clamp(value: number, min: number, max: number): number {
  if (value < min) return min;
  if (value > max) return max;
  return value;
}

export function normalizeVirtualWasdConfig(raw?: Partial<VirtualWasdConfig>): VirtualWasdConfig {
  const def = defaultVirtualWasdConfig();
  return {
    leftVp: typeof raw?.leftVp === 'number' && Number.isFinite(raw.leftVp) ? clamp(raw.leftVp, 0, 1600) : def.leftVp,
    bottomVp: typeof raw?.bottomVp === 'number' && Number.isFinite(raw.bottomVp) ? clamp(raw.bottomVp, 0, 1200) : def.bottomVp,
    scale: typeof raw?.scale === 'number' && Number.isFinite(raw.scale) ? clamp(raw.scale, MIN_SCALE, MAX_SCALE) : def.scale,
    opacity: typeof raw?.opacity === 'number' && Number.isFinite(raw.opacity) ? clamp(raw.opacity, MIN_OPACITY, MAX_OPACITY) : def.opacity,
  };
}

export async function loadVirtualWasdConfig(): Promise<VirtualWasdConfig> {
  try {
    const raw = await PreferencesUtil.get<string>(WASD_CONFIG_PREF_KEY, '');
    if (!raw || raw.trim().length === 0) return defaultVirtualWasdConfig();
    const parsed = JSON.parse(raw) as Partial<VirtualWasdConfig>;
    return normalizeVirtualWasdConfig(parsed);
  } catch {
    return defaultVirtualWasdConfig();
  }
}

export async function saveVirtualWasdConfig(config: VirtualWasdConfig): Promise<void> {
  const safe = normalizeVirtualWasdConfig(config);
  await PreferencesUtil.put(WASD_CONFIG_PREF_KEY, JSON.stringify(safe));
}

@Component
export struct VirtualWasdOverlay {
  @Prop @Watch('onEditModeChanged') editMode: boolean = false;
  @Prop @Watch('onInputEnabledChanged') inputEnabled: boolean = true;
  @Prop config: VirtualWasdConfig = defaultVirtualWasdConfig();
  onVirtualKeyEvent: (vk: number, isDown: boolean) => void = () => {};
  onConfigChange: (config: VirtualWasdConfig) => void = () => {};
  onExitEditMode: () => void = () => {};

  @State private knobX: number = 0;
  @State private knobY: number = 0;
  @State private isActive: boolean = false;
  @State private dirW: boolean = false;
  @State private dirA: boolean = false;
  @State private dirS: boolean = false;
  @State private dirD: boolean = false;

  @State private draftLeftVp: number = 36;
  @State private draftBottomVp: number = 36;
  @State private draftScale: number = 1.0;
  @State private draftOpacity: number = 0.78;
  @State private containerWidthVp: number = 0;
  @State private containerHeightVp: number = 0;

  private activePointerId: number = -1;
  private dragPointerId: number = -1;
  private dragStartX: number = 0;
  private dragStartY: number = 0;
  private dragOriginLeftVp: number = 36;
  private dragOriginBottomVp: number = 36;
  private pressedW: boolean = false;
  private pressedA: boolean = false;
  private pressedS: boolean = false;
  private pressedD: boolean = false;

  aboutToAppear(): void {
    this.syncDraftFromConfig();
  }

  aboutToDisappear(): void {
    this.releaseAllKeys();
  }

  private onEditModeChanged(): void {
    this.releaseAllKeys();
    if (this.editMode) {
      this.syncDraftFromConfig();
    }
  }

  private onInputEnabledChanged(): void {
    if (!this.inputEnabled) {
      this.releaseAllKeys();
    }
  }

  private syncDraftFromConfig(): void {
    const safe = normalizeVirtualWasdConfig(this.config);
    this.draftLeftVp = safe.leftVp;
    this.draftBottomVp = safe.bottomVp;
    this.draftScale = safe.scale;
    this.draftOpacity = safe.opacity;
  }

  private currentBaseSize(): number {
    return DEFAULT_BASE_SIZE_VP * (this.editMode ? this.draftScale : this.config.scale);
  }

  private currentKnobSize(): number {
    return DEFAULT_KNOB_SIZE_VP * (this.editMode ? this.draftScale : this.config.scale);
  }

  private currentOpacity(): number {
    return this.editMode ? this.draftOpacity : this.config.opacity;
  }

  private maxLeftVp(): number {
    if (this.containerWidthVp > 0) {
      return Math.max(0, Math.floor(this.containerWidthVp - this.currentBaseSize()));
    }
    return 1600;
  }

  private maxBottomVp(): number {
    if (this.containerHeightVp > 0) {
      return Math.max(0, Math.floor(this.containerHeightVp - this.currentBaseSize()));
    }
    return 1200;
  }

  private currentLeftVp(): number {
    const raw = this.editMode ? this.draftLeftVp : this.config.leftVp;
    return clamp(raw, 0, this.maxLeftVp());
  }

  private currentBottomVp(): number {
    const raw = this.editMode ? this.draftBottomVp : this.config.bottomVp;
    return clamp(raw, 0, this.maxBottomVp());
  }

  private emitKeyDiff(w: boolean, a: boolean, s: boolean, d: boolean): void {
    if (w !== this.pressedW) {
      this.pressedW = w;
      this.dirW = w;
      this.onVirtualKeyEvent(VK_W, w);
    }
    if (a !== this.pressedA) {
      this.pressedA = a;
      this.dirA = a;
      this.onVirtualKeyEvent(VK_A, a);
    }
    if (s !== this.pressedS) {
      this.pressedS = s;
      this.dirS = s;
      this.onVirtualKeyEvent(VK_S, s);
    }
    if (d !== this.pressedD) {
      this.pressedD = d;
      this.dirD = d;
      this.onVirtualKeyEvent(VK_D, d);
    }
  }

  private releaseAllKeys(): void {
    this.emitKeyDiff(false, false, false, false);
    this.activePointerId = -1;
    this.isActive = false;
    this.knobX = 0;
    this.knobY = 0;
  }

  private updateJoystickFromLocalPoint(localX: number, localY: number): void {
    const baseSize = this.currentBaseSize();
    const radius = baseSize / 2;
    const maxOffset = Math.max(12, radius - this.currentKnobSize() / 2 - 4);
    const dx = localX - radius;
    const dy = localY - radius;
    const dist = Math.hypot(dx, dy);
    if (dist > maxOffset && dist > 0) {
      const ratio = maxOffset / dist;
      this.knobX = dx * ratio;
      this.knobY = dy * ratio;
    } else {
      this.knobX = dx;
      this.knobY = dy;
    }
    const nx = maxOffset > 0 ? this.knobX / maxOffset : 0;
    const ny = maxOffset > 0 ? this.knobY / maxOffset : 0;
    const normDist = Math.hypot(nx, ny);
    if (normDist < DEADZONE_RATIO) {
      this.emitKeyDiff(false, false, false, false);
      return;
    }
    const w = ny < -DIRECTION_THRESHOLD;
    const s = ny > DIRECTION_THRESHOLD;
    const a = nx < -DIRECTION_THRESHOLD;
    const d = nx > DIRECTION_THRESHOLD;
    this.emitKeyDiff(w, a, s, d);
  }

  private handleJoystickTouch(event: TouchEvent): void {
    if (this.editMode) {
      this.handleEditDragTouch(event);
      return;
    }
    if (!this.inputEnabled) {
      this.releaseAllKeys();
      return;
    }
    const changed = event.changedTouches;
    if (!changed || changed.length === 0) return;

    if (event.type === TouchType.Down && this.activePointerId === -1) {
      const t = changed[0];
      this.activePointerId = t.id;
      this.isActive = true;
      this.updateJoystickFromLocalPoint(t.x, t.y);
      return;
    }

    if (event.type === TouchType.Move) {
      const active = changed.find((t) => t.id === this.activePointerId);
      if (active) {
        this.updateJoystickFromLocalPoint(active.x, active.y);
      }
      return;
    }

    if (event.type === TouchType.Up || event.type === TouchType.Cancel) {
      const ended = changed.find((t) => t.id === this.activePointerId);
      if (ended || event.type === TouchType.Cancel) {
        this.releaseAllKeys();
      }
    }
  }

  private handleEditDragTouch(event: TouchEvent): void {
    const changed = event.changedTouches;
    if (!changed || changed.length === 0) return;
    if (event.type === TouchType.Down) {
      if (this.dragPointerId !== -1) return;
      const t = changed[0];
      this.dragPointerId = t.id;
      this.dragStartX = t.windowX;
      this.dragStartY = t.windowY;
      this.dragOriginLeftVp = this.currentLeftVp();
      this.dragOriginBottomVp = this.currentBottomVp();
      return;
    }
    const t = changed.find((item) => item.id === this.dragPointerId);
    if (!t) return;
    if (event.type === TouchType.Move) {
      const dx = t.windowX - this.dragStartX;
      const dy = t.windowY - this.dragStartY;
      this.draftLeftVp = clamp(Math.round(this.dragOriginLeftVp + dx), 0, this.maxLeftVp());
      this.draftBottomVp = clamp(Math.round(this.dragOriginBottomVp - dy), 0, this.maxBottomVp());
      return;
    }
    if (event.type === TouchType.Up || event.type === TouchType.Cancel) {
      this.dragPointerId = -1;
      this.emitDraftConfig();
    }
  }

  private emitDraftConfig(): void {
    this.onConfigChange({
      leftVp: this.draftLeftVp,
      bottomVp: this.draftBottomVp,
      scale: this.draftScale,
      opacity: this.draftOpacity,
    });
  }

  private resetDraftConfig(): void {
    const def = defaultVirtualWasdConfig();
    this.draftLeftVp = def.leftVp;
    this.draftBottomVp = def.bottomVp;
    this.draftScale = def.scale;
    this.draftOpacity = def.opacity;
    this.emitDraftConfig();
  }

  private adjustScale(delta: number): void {
    this.draftScale = clamp(Math.round((this.draftScale + delta) * 100) / 100, MIN_SCALE, MAX_SCALE);
    this.emitDraftConfig();
  }

  private adjustOpacity(delta: number): void {
    this.draftOpacity = clamp(Math.round((this.draftOpacity + delta) * 100) / 100, MIN_OPACITY, MAX_OPACITY);
    this.emitDraftConfig();
  }

  @Builder
  private EditToolbar() {
    Column({ space: 8 }) {
      Row({ space: 10 }) {
        Text('编辑虚拟摇杆')
          .fontSize(13)
          .fontWeight(FontWeight.Medium)
          .fontColor('#FFFFFF')
        Text('拖动摇杆调整位置')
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

      Row({ space: 8 }) {
        Text('大小')
          .fontSize(11)
          .fontColor('#B1BDD1')
          .width(28)
        Button('-')
          .width(26).height(26).padding(0).fontSize(14)
          .backgroundColor('#222C3E')
          .fontColor('#F0F4FF')
          .onClick(() => { this.adjustScale(-0.05); })
        Slider({
          value: Math.round(this.draftScale * 100),
          min: 60,
          max: 160,
          step: 5,
          style: SliderStyle.OutSet
        })
          .layoutWeight(1)
          .selectedColor('#3261E7')
          .trackColor('#2C374B')
          .onChange((value: number) => {
            this.draftScale = clamp(Math.round(value) / 100, MIN_SCALE, MAX_SCALE);
            this.emitDraftConfig();
          })
        Button('+')
          .width(26).height(26).padding(0).fontSize(14)
          .backgroundColor('#222C3E')
          .fontColor('#F0F4FF')
          .onClick(() => { this.adjustScale(0.05); })
        Text(`${Math.round(this.draftScale * 100)}%`)
          .fontSize(11)
          .fontColor('#94B7FF')
          .width(38)
          .textAlign(TextAlign.End)
      }
      .width('100%')

      Row({ space: 8 }) {
        Text('透明')
          .fontSize(11)
          .fontColor('#B1BDD1')
          .width(28)
        Button('-')
          .width(26).height(26).padding(0).fontSize(14)
          .backgroundColor('#222C3E')
          .fontColor('#F0F4FF')
          .onClick(() => { this.adjustOpacity(-0.05); })
        Slider({
          value: Math.round(this.draftOpacity * 100),
          min: 25,
          max: 100,
          step: 5,
          style: SliderStyle.OutSet
        })
          .layoutWeight(1)
          .selectedColor('#3261E7')
          .trackColor('#2C374B')
          .onChange((value: number) => {
            this.draftOpacity = clamp(Math.round(value) / 100, MIN_OPACITY, MAX_OPACITY);
            this.emitDraftConfig();
          })
        Button('+')
          .width(26).height(26).padding(0).fontSize(14)
          .backgroundColor('#222C3E')
          .fontColor('#F0F4FF')
          .onClick(() => { this.adjustOpacity(0.05); })
        Text(`${Math.round(this.draftOpacity * 100)}%`)
          .fontSize(11)
          .fontColor('#94B7FF')
          .width(38)
          .textAlign(TextAlign.End)
      }
      .width('100%')
    }
    .width('90%')
    .constraintSize({ maxWidth: 420 })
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
    Stack({ alignContent: Alignment.BottomStart }) {
      if (this.editMode) {
        Column()
          .width('100%')
          .height('100%')
          .backgroundColor('#33000000')
      }

      // Honor of Kings style circular WASD joystick
      Stack({ alignContent: Alignment.Center }) {
        // Outer translucent ring
        Circle()
          .width(this.currentBaseSize())
          .height(this.currentBaseSize())
          .fill(this.isActive ? '#44181F2E' : '#2C0E1420')
          .stroke(this.editMode ? '#CC3261E7' : (this.isActive ? '#CC94B7FF' : '#55FFFFFF'))
          .strokeWidth(this.editMode ? 2.5 : 1.5)

        // Inner guide ring
        Circle()
          .width(this.currentBaseSize() * 0.62)
          .height(this.currentBaseSize() * 0.62)
          .fill(Color.Transparent)
          .stroke('#2AFFFFFF')
          .strokeWidth(1)

        // Directional W/A/S/D labels
        Text('W')
          .fontSize(11)
          .fontWeight(FontWeight.Medium)
          .fontColor(this.dirW ? '#FF94B7FF' : '#88FFFFFF')
          .position({ top: 8, left: '50%' })
          .translate({ x: '-50%' })
        Text('S')
          .fontSize(11)
          .fontWeight(FontWeight.Medium)
          .fontColor(this.dirS ? '#FF94B7FF' : '#88FFFFFF')
          .position({ bottom: 8, left: '50%' })
          .translate({ x: '-50%' })
        Text('A')
          .fontSize(11)
          .fontWeight(FontWeight.Medium)
          .fontColor(this.dirA ? '#FF94B7FF' : '#88FFFFFF')
          .position({ left: 10, top: '50%' })
          .translate({ y: '-50%' })
        Text('D')
          .fontSize(11)
          .fontWeight(FontWeight.Medium)
          .fontColor(this.dirD ? '#FF94B7FF' : '#88FFFFFF')
          .position({ right: 10, top: '50%' })
          .translate({ y: '-50%' })

        // Center draggable thumb knob
        Circle()
          .width(this.currentKnobSize())
          .height(this.currentKnobSize())
          .fill(this.editMode ? '#CC3261E7' : (this.isActive ? '#DD94B7FF' : '#AAFFFFFF'))
          .stroke(this.isActive ? '#FFFFFFFF' : '#88FFFFFF')
          .strokeWidth(1.5)
          .shadow({ radius: 6, color: '#66000000', offsetY: 2 })
          .translate({ x: this.knobX, y: this.knobY })
      }
      .width(this.currentBaseSize())
      .height(this.currentBaseSize())
      .opacity(this.currentOpacity())
      .position({ left: this.currentLeftVp(), bottom: this.currentBottomVp() })
      .hitTestBehavior(HitTestMode.Block)
      .onTouch((event: TouchEvent) => {
        this.handleJoystickTouch(event);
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
