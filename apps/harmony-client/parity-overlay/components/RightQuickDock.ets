/*
 * PiuLink for HarmonyOS
 * Customizable right-side quick action & shortcut dock for StreamPage.
 */
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { VirtualKey } from '../service/customkey/CustomKeyTypes';

export const RIGHT_DOCK_PREF_KEY = 'piulink.rightDock.items';
export const RIGHT_DOCK_MAX_ITEMS = 12;

export type RightDockItemType = 'function' | 'shortcut';

export interface RightDockItem {
  id: string;
  type: RightDockItemType;
  action: string;
  keyCodes: number[];
  modifiers: number; // 1=Shift, 2=Ctrl, 4=Alt, 8=Win
  icon: string;
  label: string;
}

export interface RightDockFunctionSpec {
  id: string;
  label: string;
  subtitle: string;
  defaultIcon: string;
}

export interface RightDockShortcutPreset {
  label: string;
  icon: string;
  vk: number;
  modifiers: number;
}

export interface RightDockKeyOption {
  label: string;
  vk: number;
}

export const RIGHT_DOCK_FUNCTIONS: RightDockFunctionSpec[] = [
  { id: 'keyboard', label: '屏幕键盘', subtitle: '打开或收起键盘', defaultIcon: '⌨' },
  { id: 'show_desktop', label: '显示桌面', subtitle: 'Win+D', defaultIcon: '⊞' },
  { id: 'screenshot', label: '区域截屏', subtitle: 'Win+Shift+S', defaultIcon: '✂' },
  { id: 'print_screen', label: '全屏截图', subtitle: 'PrtSc', defaultIcon: '▣' },
  { id: 'task_view', label: '任务视图', subtitle: 'Win+Tab', defaultIcon: '▤' },
  { id: 'window_next', label: '切换窗口', subtitle: 'Alt+Tab', defaultIcon: '⇄' },
  { id: 'window_previous', label: '上一窗口', subtitle: 'Alt+Shift+Tab', defaultIcon: '↩' },
  { id: 'close_window', label: '关闭窗口', subtitle: 'Alt+F4', defaultIcon: '✕' },
  { id: 'task_manager', label: '任务管理器', subtitle: 'Ctrl+Shift+Esc', defaultIcon: '☰' },
  { id: 'stats', label: '性能统计', subtitle: '开关帧率与延迟面板', defaultIcon: '∿' },
  { id: 'mouse_mode', label: '触控模式', subtitle: '切换触控板/直触', defaultIcon: '▲' },
  { id: 'game_look', label: '游戏视角', subtitle: '滑动旋转 3D 视角', defaultIcon: '◉' },
  { id: 'virtual_wasd', label: '虚拟摇杆', subtitle: '开关左下角 WASD 摇杆', defaultIcon: '⊕' },
  { id: 'edit_controls', label: '编辑按键', subtitle: '调整摇杆位置/大小/透明度', defaultIcon: '⚙' },
  { id: 'menu', label: '串流菜单', subtitle: '打开串流菜单', defaultIcon: '≡' },
  { id: 'shortcut_bar', label: '底部快捷键栏', subtitle: '开关底部独立快捷键栏', defaultIcon: '⌘' },
  { id: 'custom_keys', label: '自定义按键', subtitle: '开关屏幕按键层', defaultIcon: '⚡' },
];

export const RIGHT_DOCK_ICONS: string[] = [
  '⌨', '⊞', '✂', '▣', '▤',
  '⇄', '↩', '✕', '☰', '∿',
  '▲', '≡', '⚡', '⧉', '⎗',
  '↶', '↓', '⌕', '⛨', '>_',
  '★', '⚙', '⏻', '◉', '◰', '⊕', '⌘',
];

export const RIGHT_DOCK_KEYS: RightDockKeyOption[] = [
  { label: 'A', vk: 0x41 }, { label: 'B', vk: 0x42 }, { label: 'C', vk: 0x43 }, { label: 'D', vk: 0x44 },
  { label: 'E', vk: 0x45 }, { label: 'F', vk: 0x46 }, { label: 'G', vk: 0x47 }, { label: 'H', vk: 0x48 },
  { label: 'I', vk: 0x49 }, { label: 'J', vk: 0x4A }, { label: 'K', vk: 0x4B }, { label: 'L', vk: 0x4C },
  { label: 'M', vk: 0x4D }, { label: 'N', vk: 0x4E }, { label: 'O', vk: 0x4F }, { label: 'P', vk: 0x50 },
  { label: 'Q', vk: 0x51 }, { label: 'R', vk: 0x52 }, { label: 'S', vk: 0x53 }, { label: 'T', vk: 0x54 },
  { label: 'U', vk: 0x55 }, { label: 'V', vk: 0x56 }, { label: 'W', vk: 0x57 }, { label: 'X', vk: 0x58 },
  { label: 'Y', vk: 0x59 }, { label: 'Z', vk: 0x5A },
  { label: '0', vk: 0x30 }, { label: '1', vk: 0x31 }, { label: '2', vk: 0x32 }, { label: '3', vk: 0x33 },
  { label: '4', vk: 0x34 }, { label: '5', vk: 0x35 }, { label: '6', vk: 0x36 }, { label: '7', vk: 0x37 },
  { label: '8', vk: 0x38 }, { label: '9', vk: 0x39 },
  { label: 'Esc', vk: VirtualKey.VK_ESCAPE }, { label: 'Tab', vk: VirtualKey.VK_TAB },
  { label: 'Enter', vk: VirtualKey.VK_RETURN }, { label: 'Space', vk: VirtualKey.VK_SPACE },
  { label: 'Backspace', vk: 0x08 }, { label: 'Delete', vk: 0x2E },
  { label: 'Home', vk: 0x24 }, { label: 'End', vk: 0x23 }, { label: 'PgUp', vk: 0x21 }, { label: 'PgDn', vk: 0x22 },
  { label: 'PrtSc', vk: 0x2C },
  { label: 'F1', vk: 0x70 }, { label: 'F2', vk: 0x71 }, { label: 'F3', vk: 0x72 }, { label: 'F4', vk: VirtualKey.VK_F4 },
  { label: 'F5', vk: 0x74 }, { label: 'F6', vk: 0x75 }, { label: 'F7', vk: 0x76 }, { label: 'F8', vk: 0x77 },
  { label: 'F9', vk: 0x78 }, { label: 'F10', vk: 0x79 }, { label: 'F11', vk: 0x7A }, { label: 'F12', vk: 0x7B },
];

export const RIGHT_DOCK_SHORTCUT_PRESETS: RightDockShortcutPreset[] = [
  { label: '复制', icon: '⧉', vk: 0x43, modifiers: 2 },
  { label: '粘贴', icon: '⎗', vk: 0x56, modifiers: 2 },
  { label: '撤销', icon: '↶', vk: 0x5A, modifiers: 2 },
  { label: '保存', icon: '↓', vk: 0x53, modifiers: 2 },
  { label: '全选', icon: '▤', vk: 0x41, modifiers: 2 },
  { label: '查找', icon: '⌕', vk: 0x46, modifiers: 2 },
  { label: '关闭标签', icon: '✕', vk: 0x57, modifiers: 2 },
  { label: '新建标签', icon: '★', vk: 0x54, modifiers: 2 },
  { label: '资源管理器', icon: '⊞', vk: 0x45, modifiers: 8 },
  { label: '锁屏', icon: '⛨', vk: 0x4C, modifiers: 8 },
  { label: '刷新', icon: '⇄', vk: 0x74, modifiers: 0 },
  { label: '全屏', icon: '◰', vk: 0x7A, modifiers: 0 },
  { label: 'Esc', icon: '↩', vk: VirtualKey.VK_ESCAPE, modifiers: 0 },
];

export function defaultRightDockItems(): RightDockItem[] {
  return [
    {
      id: 'keyboard',
      type: 'function',
      action: 'keyboard',
      keyCodes: [],
      modifiers: 0,
      icon: '⌨',
      label: '屏幕键盘',
    },
  ];
}

export function formatRightDockChord(vk: number, modifiers: number): string {
  const parts: string[] = [];
  if ((modifiers & 2) !== 0) parts.push('Ctrl');
  if ((modifiers & 4) !== 0) parts.push('Alt');
  if ((modifiers & 1) !== 0) parts.push('Shift');
  if ((modifiers & 8) !== 0) parts.push('Win');
  const found = RIGHT_DOCK_KEYS.find((k) => k.vk === vk);
  parts.push(found ? found.label : `0x${vk.toString(16).toUpperCase()}`);
  return parts.join('+');
}

export function rightDockKeysFromChord(vk: number, modifiers: number): number[] {
  const keys: number[] = [];
  if ((modifiers & 2) !== 0) keys.push(VirtualKey.VK_CONTROL);
  if ((modifiers & 4) !== 0) keys.push(0x12); // VK_MENU (Alt)
  if ((modifiers & 1) !== 0) keys.push(0x10); // VK_SHIFT
  if ((modifiers & 8) !== 0) keys.push(VirtualKey.VK_LWIN);
  keys.push(vk);
  return keys;
}

export function rightDockItemSubtitle(item: RightDockItem): string {
  if (item.type === 'shortcut') {
    const vk = item.keyCodes.length > 0 ? item.keyCodes[0] : 0;
    return `快捷键 · ${formatRightDockChord(vk, item.modifiers)}`;
  }
  const spec = RIGHT_DOCK_FUNCTIONS.find((f) => f.id === item.action);
  return spec ? `功能键 · ${spec.subtitle}` : '功能键';
}

export async function loadRightDockItems(): Promise<RightDockItem[]> {
  try {
    const raw = await PreferencesUtil.get<string>(RIGHT_DOCK_PREF_KEY, '');
    if (!raw || raw.trim().length === 0) return defaultRightDockItems();
    const parsed = JSON.parse(raw) as RightDockItem[];
    if (!Array.isArray(parsed) || parsed.length === 0) return defaultRightDockItems();
    const valid = parsed
      .filter((item) => {
        if (!item || typeof item.id !== 'string') return false;
        if (item.type === 'function') return typeof item.action === 'string';
        if (item.type === 'shortcut') return Array.isArray(item.keyCodes);
        return false;
      })
      .map((item): RightDockItem => ({
        id: item.id,
        type: item.type,
        action: typeof item.action === 'string' ? item.action : '',
        keyCodes: Array.isArray(item.keyCodes) ? item.keyCodes.filter((k) => typeof k === 'number') : [],
        modifiers: typeof item.modifiers === 'number' ? item.modifiers : 0,
        icon: typeof item.icon === 'string' ? item.icon : '',
        label: typeof item.label === 'string' ? item.label : '',
      }))
      .filter((item): boolean => item.type !== 'shortcut' || item.keyCodes.length > 0)
      .slice(0, RIGHT_DOCK_MAX_ITEMS);
    return valid.length > 0 ? valid : defaultRightDockItems();
  } catch {
    return defaultRightDockItems();
  }
}

export async function saveRightDockItems(items: RightDockItem[]): Promise<void> {
  const safe = items.length > 0 ? items.slice(0, RIGHT_DOCK_MAX_ITEMS) : defaultRightDockItems();
  await PreferencesUtil.put(RIGHT_DOCK_PREF_KEY, JSON.stringify(safe));
}

@Component
export struct RightQuickDock {
  @Prop items: RightDockItem[] = defaultRightDockItems();
  @Prop activeActions: string[] = [];
  @Prop dockOpacity: number = 1.0;
  onAction: (item: RightDockItem) => void = () => {};
  onEdit: () => void = () => {};

  private isItemActive(item: RightDockItem): boolean {
    return item.type === 'function' && this.activeActions.includes(item.action);
  }

  build() {
    Scroll() {
      Column({ space: 2 }) {
        ForEach(this.items, (item: RightDockItem) => {
          Button() {
            Text(item.icon || '⚡')
              .fontSize(18)
              .fontColor(this.isItemActive(item) ? '#FFFFFF' : '#F0F4FF')
          }
          .type(ButtonType.Normal)
          .width(42)
          .height(42)
          .borderRadius(11)
          .backgroundColor(this.isItemActive(item) ? '#E63261E7' : Color.Transparent)
          .border({
            width: this.isItemActive(item) ? 1 : 0,
            color: this.isItemActive(item) ? '#8094B7FF' : Color.Transparent,
          })
          .clickEffect({ level: ClickEffectLevel.LIGHT, scale: 0.9 })
          .onClick(() => {
            this.onAction(item);
          })
          .gesture(
            LongPressGesture({ repeat: false })
              .onAction(() => {
                this.onEdit();
              })
          )
        }, (item: RightDockItem) => item.id)
      }
    }
    .scrollable(ScrollDirection.Vertical)
    .scrollBar(BarState.Off)
    .constraintSize({ maxHeight: '85%' })
    .padding(4)
    .borderRadius(16)
    .backgroundColor('#E6181F2E')
    .backdropBlur(24)
    .border({ width: 1, color: '#2C374B' })
    .shadow({ radius: 12, color: '#55050913', offsetY: 2 })
    .opacity(this.dockOpacity)
    .animation({ duration: 250, curve: Curve.EaseInOut })
    .position({ right: 6, top: '50%' })
    .translate({ y: '-50%' })
  }
}

@CustomDialog
export struct RightQuickDockEditorDialog {
  controller: CustomDialogController;
  @State working: RightDockItem[] = defaultRightDockItems();
  @State editingIndex: number = -1;
  @State draftType: RightDockItemType = 'function';
  @State draftAction: string = 'show_desktop';
  @State draftVk: number = 0x43;
  @State draftMods: number = 2;
  @State draftIcon: string = '⊞';
  @State draftLabel: string = '';
  initialItems: RightDockItem[] = defaultRightDockItems();
  onSave: (items: RightDockItem[]) => void = () => {};
  onDismiss: () => void = () => {};

  aboutToDisappear(): void {
    this.onDismiss();
  }

  aboutToAppear(): void {
    this.working = this.initialItems.map((it): RightDockItem => ({
      id: it.id,
      type: it.type,
      action: it.action,
      keyCodes: [...it.keyCodes],
      modifiers: it.modifiers,
      icon: it.icon,
      label: it.label,
    }));
  }

  private openItemEditor(index: number, type: RightDockItemType): void {
    this.editingIndex = index;
    if (index >= 0 && index < this.working.length) {
      const it = this.working[index];
      this.draftType = it.type;
      this.draftAction = it.action || 'keyboard';
      this.draftVk = it.keyCodes.length > 0 ? it.keyCodes[0] : 0x43;
      this.draftMods = it.modifiers;
      this.draftIcon = it.icon || '⚡';
      this.draftLabel = it.label || '';
    } else {
      this.draftType = type;
      if (type === 'function') {
        this.draftAction = 'show_desktop';
        this.draftIcon = '⊞';
        this.draftLabel = '显示桌面';
      } else {
        this.draftVk = 0x43;
        this.draftMods = 2;
        this.draftIcon = '⧉';
        this.draftLabel = '复制';
      }
    }
  }

  private commitDraft(): void {
    const id = this.editingIndex >= 0
      ? this.working[this.editingIndex].id
      : `dock_${Date.now()}_${Math.floor(Math.random() * 1000)}`;
    const fnSpec = RIGHT_DOCK_FUNCTIONS.find((f) => f.id === this.draftAction);
    const label = this.draftLabel.trim() || (
      this.draftType === 'function'
        ? (fnSpec ? fnSpec.label : this.draftAction)
        : formatRightDockChord(this.draftVk, this.draftMods)
    );
    const item: RightDockItem = {
      id,
      type: this.draftType,
      action: this.draftType === 'function' ? this.draftAction : '',
      keyCodes: this.draftType === 'shortcut' ? [this.draftVk] : [],
      modifiers: this.draftType === 'shortcut' ? this.draftMods : 0,
      icon: this.draftIcon || '⚡',
      label,
    };
    const next = [...this.working];
    if (this.editingIndex >= 0 && this.editingIndex < next.length) {
      next[this.editingIndex] = item;
    } else if (next.length < RIGHT_DOCK_MAX_ITEMS) {
      next.push(item);
    }
    this.working = next;
    this.editingIndex = -1;
  }

  private toggleMod(bit: number): void {
    this.draftMods = (this.draftMods & bit) !== 0 ? (this.draftMods & ~bit) : (this.draftMods | bit);
  }

  build() {
    Column({ space: 10 }) {
      Text(this.editingIndex === -1 ? '右侧按钮自定义' : '编辑右侧按钮')
        .fontSize(17)
        .fontWeight(FontWeight.Medium)
        .fontColor('#FFFFFF')
        .width('100%')

      if (this.editingIndex === -1) {
        Scroll() {
          Column({ space: 8 }) {
            Text('长按右侧任意按钮也可打开本页面。支持添加功能键或带自定义图标的快捷键。')
              .fontSize(12)
              .fontColor('#A0FFFFFF')
              .width('100%')

            ForEach(this.working, (item: RightDockItem, idx: number) => {
              Row({ space: 8 }) {
                Text(item.icon || '⚡')
                  .fontSize(18)
                  .width(28)
                  .textAlign(TextAlign.Center)
                Column({ space: 2 }) {
                  Text(item.label || item.action)
                    .fontSize(14)
                    .fontColor('#FFFFFF')
                  Text(rightDockItemSubtitle(item))
                    .fontSize(11)
                    .fontColor('#99FFFFFF')
                }
                .layoutWeight(1)
                .alignItems(HorizontalAlign.Start)
                .onClick(() => { this.openItemEditor(idx, item.type); })

                Button('↑')
                  .fontSize(12)
                  .width(28).height(28).padding(0)
                  .backgroundColor('#22FFFFFF')
                  .enabled(idx > 0)
                  .onClick(() => {
                    const next = [...this.working];
                    const moved = next.splice(idx, 1)[0];
                    next.splice(idx - 1, 0, moved);
                    this.working = next;
                  })
                Button('↓')
                  .fontSize(12)
                  .width(28).height(28).padding(0)
                  .backgroundColor('#22FFFFFF')
                  .enabled(idx < this.working.length - 1)
                  .onClick(() => {
                    const next = [...this.working];
                    const moved = next.splice(idx, 1)[0];
                    next.splice(idx + 1, 0, moved);
                    this.working = next;
                  })
                Button('✕')
                  .fontSize(12)
                  .width(28).height(28).padding(0)
                  .backgroundColor('#47212C')
                  .fontColor('#FF949A')
                  .enabled(this.working.length > 1)
                  .onClick(() => {
                    const next = [...this.working];
                    next.splice(idx, 1);
                    this.working = next;
                  })
              }
              .width('100%')
              .padding(9)
              .borderRadius(12)
              .backgroundColor('#222C3E')
              .border({ width: 1, color: '#2C374B' })
            }, (item: RightDockItem) => item.id)

            Row({ space: 8 }) {
              Button('+ 功能键')
                .layoutWeight(1)
                .height(38)
                .fontSize(13)
                .fontColor('#94B7FF')
                .backgroundColor('#20365A')
                .borderRadius(10)
                .onClick(() => {
                  if (this.working.length < RIGHT_DOCK_MAX_ITEMS) this.openItemEditor(-2, 'function');
                })
              Button('+ 快捷键')
                .layoutWeight(1)
                .height(38)
                .fontSize(13)
                .fontColor('#94B7FF')
                .backgroundColor('#20365A')
                .borderRadius(10)
                .onClick(() => {
                  if (this.working.length < RIGHT_DOCK_MAX_ITEMS) this.openItemEditor(-2, 'shortcut');
                })
            }
            .width('100%')
          }
        }
        .constraintSize({ maxHeight: '60%' })

        Row({ space: 8 }) {
          Button('恢复默认')
            .fontSize(13)
            .fontColor('#B1BDD1')
            .backgroundColor('#222C3E')
            .borderRadius(10)
            .onClick(() => { this.working = defaultRightDockItems(); })
          Blank()
          Button('取消')
            .fontSize(13)
            .fontColor('#B1BDD1')
            .backgroundColor('#222C3E')
            .borderRadius(10)
            .onClick(() => { this.controller.close(); })
          Button('保存')
            .fontSize(13)
            .fontColor('#FFFFFF')
            .backgroundColor('#3261E7')
            .borderRadius(10)
            .onClick(() => {
              this.onSave(this.working);
              this.controller.close();
            })
        }
        .width('100%')
      } else {
        Scroll() {
          Column({ space: 10 }) {
            Row({ space: 8 }) {
              Button('功能键')
                .layoutWeight(1)
                .height(34)
                .fontSize(13)
                .borderRadius(9)
                .backgroundColor(this.draftType === 'function' ? '#3261E7' : '#222C3E')
                .onClick(() => { this.draftType = 'function'; })
              Button('快捷键')
                .layoutWeight(1)
                .height(34)
                .fontSize(13)
                .borderRadius(9)
                .backgroundColor(this.draftType === 'shortcut' ? '#3261E7' : '#222C3E')
                .onClick(() => { this.draftType = 'shortcut'; })
            }
            .width('100%')

            if (this.draftType === 'function') {
              Column({ space: 6 }) {
                ForEach(RIGHT_DOCK_FUNCTIONS, (fn: RightDockFunctionSpec) => {
                  Row({ space: 8 }) {
                    Text(fn.defaultIcon).fontSize(16).width(24).textAlign(TextAlign.Center)
                    Column() {
                      Text(fn.label).fontSize(13).fontColor('#F0F4FF')
                      Text(fn.subtitle).fontSize(11).fontColor('#B1BDD1')
                    }.alignItems(HorizontalAlign.Start).layoutWeight(1)
                  }
                  .padding(9)
                  .width('100%')
                  .borderRadius(10)
                  .backgroundColor(this.draftAction === fn.id ? '#20365A' : '#222C3E')
                  .border({ width: 1, color: this.draftAction === fn.id ? '#6694B7FF' : '#2C374B' })
                  .onClick(() => {
                    this.draftAction = fn.id;
                    this.draftIcon = fn.defaultIcon;
                    this.draftLabel = fn.label;
                  })
                }, (fn: RightDockFunctionSpec) => fn.id)
              }
            } else {
              Scroll() {
                Row({ space: 6 }) {
                  ForEach(RIGHT_DOCK_SHORTCUT_PRESETS, (p: RightDockShortcutPreset) => {
                    Button(p.label)
                      .fontSize(11)
                      .height(28)
                      .padding({ left: 10, right: 10 })
                      .borderRadius(8)
                      .backgroundColor('#222C3E')
                      .onClick(() => {
                        this.draftVk = p.vk;
                        this.draftMods = p.modifiers;
                        this.draftIcon = p.icon;
                        this.draftLabel = p.label;
                      })
                  }, (p: RightDockShortcutPreset) => p.label)
                }
              }
              .scrollable(ScrollDirection.Horizontal)
              .scrollBar(BarState.Off)
              .width('100%')

              Row({ space: 6 }) {
                Button('Ctrl').layoutWeight(1).height(32).fontSize(12).borderRadius(8)
                  .backgroundColor((this.draftMods & 2) !== 0 ? '#3261E7' : '#222C3E')
                  .onClick(() => { this.toggleMod(2); })
                Button('Alt').layoutWeight(1).height(32).fontSize(12).borderRadius(8)
                  .backgroundColor((this.draftMods & 4) !== 0 ? '#3261E7' : '#222C3E')
                  .onClick(() => { this.toggleMod(4); })
                Button('Shift').layoutWeight(1).height(32).fontSize(12).borderRadius(8)
                  .backgroundColor((this.draftMods & 1) !== 0 ? '#3261E7' : '#222C3E')
                  .onClick(() => { this.toggleMod(1); })
                Button('Win').layoutWeight(1).height(32).fontSize(12).borderRadius(8)
                  .backgroundColor((this.draftMods & 8) !== 0 ? '#3261E7' : '#222C3E')
                  .onClick(() => { this.toggleMod(8); })
              }.width('100%')

              Flex({ wrap: FlexWrap.Wrap }) {
                ForEach(RIGHT_DOCK_KEYS, (k: RightDockKeyOption) => {
                  Button(k.label)
                    .fontSize(11)
                    .height(28)
                    .padding({ left: 8, right: 8 })
                    .margin(2)
                    .borderRadius(7)
                    .backgroundColor(this.draftVk === k.vk ? '#3261E7' : '#222C3E')
                    .onClick(() => { this.draftVk = k.vk; })
                }, (k: RightDockKeyOption) => `${k.vk}`)
              }
            }

            Text('选择图标 / Logo').fontSize(12).fontColor('#B1BDD1').width('100%')
            Flex({ wrap: FlexWrap.Wrap }) {
              ForEach(RIGHT_DOCK_ICONS, (icon: string) => {
                Button(icon)
                  .fontSize(16)
                  .width(38)
                  .height(38)
                  .padding(0)
                  .margin(3)
                  .borderRadius(9)
                  .backgroundColor(this.draftIcon === icon ? '#3261E7' : '#222C3E')
                  .onClick(() => { this.draftIcon = icon; })
              }, (icon: string) => icon)
            }

            TextInput({ placeholder: '显示名称（可选）', text: this.draftLabel })
              .height(38)
              .fontSize(13)
              .fontColor('#F0F4FF')
              .placeholderColor('#96A7BF')
              .backgroundColor('#222C3E')
              .border({ width: 1, color: '#2C374B' })
              .borderRadius(10)
              .onChange((val: string) => { this.draftLabel = val; })
          }
        }
        .constraintSize({ maxHeight: '60%' })

        Row({ space: 8 }) {
          Button('返回')
            .fontSize(13)
            .fontColor('#B1BDD1')
            .backgroundColor('#222C3E')
            .borderRadius(10)
            .onClick(() => { this.editingIndex = -1; })
          Blank()
          Button('确定')
            .fontSize(13)
            .fontColor('#FFFFFF')
            .backgroundColor('#3261E7')
            .borderRadius(10)
            .onClick(() => { this.commitDraft(); })
        }
        .width('100%')
      }
    }
    .padding(18)
    .width('92%')
    .constraintSize({ maxWidth: 420, maxHeight: '90%' })
    .borderRadius(20)
    .backgroundColor('#F5181F2E')
    .backdropBlur(30)
    .border({ width: 1, color: '#2C374B' })
  }
}
