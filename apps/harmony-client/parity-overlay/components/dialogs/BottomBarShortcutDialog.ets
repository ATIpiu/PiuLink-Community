/*
 * PiuLink for HarmonyOS
 * 底部快捷键栏自定义快捷键添加弹窗（修饰键 + 主键 + 自定义标签）
 */

import {
  RIGHT_DOCK_KEYS,
  RightDockKeyOption,
  formatRightDockChord,
  rightDockKeysFromChord
} from '../RightQuickDock';

export interface CustomBottomShortcut {
  id: string;
  label: string;
  keys: number[];
}

@CustomDialog
export struct BottomBarShortcutDialog {
  controller: CustomDialogController;
  onAdd: (item: CustomBottomShortcut) => void = () => {};
  onDismiss: () => void = () => {};

  @State private draftMods: number = 2; // 1=Shift, 2=Ctrl, 4=Alt, 8=Win
  @State private draftVk: number = 0x43; // C
  @State private draftLabel: string = '';

  aboutToDisappear(): void {
    this.onDismiss();
  }

  private toggleMod(bit: number): void {
    this.draftMods = (this.draftMods & bit) !== 0 ? (this.draftMods & ~bit) : (this.draftMods | bit);
  }

  private commit(): void {
    const chordText = formatRightDockChord(this.draftVk, this.draftMods);
    const label = this.draftLabel.trim() || chordText;
    const item: CustomBottomShortcut = {
      id: `custom_${Date.now()}_${Math.floor(Math.random() * 10000)}`,
      label: label,
      keys: rightDockKeysFromChord(this.draftVk, this.draftMods)
    };
    this.onAdd(item);
    this.controller.close();
  }

  build() {
    Column({ space: 12 }) {
      Row() {
        Text('添加自定义快捷键')
          .fontSize(17)
          .fontWeight(FontWeight.Bold)
          .fontColor('#FFFFFF')
        Blank()
        Text(formatRightDockChord(this.draftVk, this.draftMods))
          .fontSize(12)
          .fontWeight(FontWeight.Medium)
          .fontColor('#94B7FF')
          .padding({ left: 8, right: 8, top: 3, bottom: 3 })
          .borderRadius(7)
          .backgroundColor('#20365A')
      }
      .width('100%')

      Text('修饰键（可多选）')
        .fontSize(12)
        .fontColor('#B1BDD1')
        .width('100%')

      Row({ space: 6 }) {
        Button('Ctrl')
          .layoutWeight(1).height(34).fontSize(12.5).borderRadius(8)
          .fontColor('#FFFFFF')
          .backgroundColor((this.draftMods & 2) !== 0 ? '#3261E7' : '#222C3E')
          .onClick(() => this.toggleMod(2))
        Button('Alt')
          .layoutWeight(1).height(34).fontSize(12.5).borderRadius(8)
          .fontColor('#FFFFFF')
          .backgroundColor((this.draftMods & 4) !== 0 ? '#3261E7' : '#222C3E')
          .onClick(() => this.toggleMod(4))
        Button('Shift')
          .layoutWeight(1).height(34).fontSize(12.5).borderRadius(8)
          .fontColor('#FFFFFF')
          .backgroundColor((this.draftMods & 1) !== 0 ? '#3261E7' : '#222C3E')
          .onClick(() => this.toggleMod(1))
        Button('Win')
          .layoutWeight(1).height(34).fontSize(12.5).borderRadius(8)
          .fontColor('#FFFFFF')
          .backgroundColor((this.draftMods & 8) !== 0 ? '#3261E7' : '#222C3E')
          .onClick(() => this.toggleMod(8))
      }
      .width('100%')

      Text('按键')
        .fontSize(12)
        .fontColor('#B1BDD1')
        .width('100%')

      Scroll() {
        Flex({ wrap: FlexWrap.Wrap }) {
          ForEach(RIGHT_DOCK_KEYS, (k: RightDockKeyOption) => {
            Button(k.label)
              .fontSize(11.5)
              .height(28)
              .padding({ left: 9, right: 9 })
              .margin(2.5)
              .borderRadius(7)
              .fontColor('#F0F4FF')
              .backgroundColor(this.draftVk === k.vk ? '#3261E7' : '#222C3E')
              .onClick(() => {
                this.draftVk = k.vk;
              })
          }, (k: RightDockKeyOption) => `${k.vk}`)
        }
      }
      .constraintSize({ maxHeight: 165 })
      .scrollBar(BarState.Off)

      TextInput({ placeholder: '自定义按钮标签（留空则显示组合键）', text: this.draftLabel })
        .height(38)
        .fontSize(13)
        .fontColor('#F0F4FF')
        .placeholderColor('#96A7BF')
        .backgroundColor('#222C3E')
        .border({ width: 1, color: '#2C374B' })
        .borderRadius(10)
        .onChange((val: string) => {
          this.draftLabel = val;
        })

      Row({ space: 8 }) {
        Button('取消')
          .layoutWeight(1)
          .height(38)
          .fontSize(13)
          .fontColor('#B1BDD1')
          .backgroundColor('#222C3E')
          .borderRadius(10)
          .onClick(() => {
            this.controller.close();
          })
        Button('添加')
          .layoutWeight(1)
          .height(38)
          .fontSize(13)
          .fontWeight(FontWeight.Medium)
          .fontColor('#FFFFFF')
          .backgroundColor('#3261E7')
          .borderRadius(10)
          .onClick(() => {
            this.commit();
          })
      }
      .width('100%')
    }
    .padding(18)
    .width('92%')
    .constraintSize({ maxWidth: 420 })
    .borderRadius(20)
    .backgroundColor('#F5181F2E')
    .backdropBlur(30)
    .border({ width: 1, color: '#2C374B' })
  }
}
