/*
 * PiuLink for HarmonyOS
 * 触控手势说明弹窗 — 覆盖触控板模式（Trackpad）与直接触控模式（Direct-Touch）
 */

interface GestureGuideItem {
  gesture: string;
  action: string;
}

const TRACKPAD_GESTURES: GestureGuideItem[] = [
  { gesture: '单指滑动', action: '移动远程鼠标光标' },
  { gesture: '单指轻点', action: '鼠标左键单击（双击后按住可拖曳）' },
  { gesture: '双指轻点', action: '鼠标右键单击' },
  { gesture: '双指上下 / 左右滑动', action: '鼠标滚轮滚动' },
  { gesture: '双指捏合 / 张开', action: '缩放远程画面' },
  { gesture: '三指拖动（画面放大时）', action: '平移放大后的画布视野' },
  { gesture: '三指轻点', action: '唤出或收起系统键盘' },
];

const DIRECT_TOUCH_GESTURES: GestureGuideItem[] = [
  { gesture: '单指轻点', action: '直接点击对应屏幕位置（鼠标左键）' },
  { gesture: '单指长按', action: '鼠标右键单击' },
  { gesture: '双指滑动（未放大时）', action: '鼠标滚轮滚动' },
  { gesture: '双指拖动（画面放大时）', action: '平移放大后的画布视野' },
  { gesture: '双指捏合 / 张开', action: '缩放远程画面' },
];

@CustomDialog
export struct TouchGesturesGuideDialog {
  controller: CustomDialogController;
  onDismiss: () => void = () => {};

  aboutToDisappear(): void {
    this.onDismiss();
  }

  @Builder
  private GestureSection(title: string, badge: string, items: GestureGuideItem[]) {
    Column({ space: 8 }) {
      Row({ space: 8 }) {
        Text(title)
          .fontSize(15)
          .fontWeight(FontWeight.Bold)
          .fontColor('#F0F4FF')
        Text(badge)
          .fontSize(11)
          .fontColor('#94B7FF')
          .padding({ left: 7, right: 7, top: 2, bottom: 2 })
          .borderRadius(6)
          .backgroundColor('#20365A')
      }
      .width('100%')

      Column({ space: 6 }) {
        ForEach(items, (item: GestureGuideItem) => {
          Row({ space: 10 }) {
            Text(item.gesture)
              .fontSize(12.5)
              .fontWeight(FontWeight.Medium)
              .fontColor('#94B7FF')
              .width(140)
            Text(item.action)
              .fontSize(12.5)
              .fontColor('#D4DEF0')
              .layoutWeight(1)
          }
          .width('100%')
          .padding({ left: 10, right: 10, top: 7, bottom: 7 })
          .borderRadius(9)
          .backgroundColor('#222C3E')
          .border({ width: 1, color: '#2C374B' })
        }, (item: GestureGuideItem) => `${title}_${item.gesture}`)
      }
      .width('100%')
    }
    .width('100%')
  }

  build() {
    Column({ space: 14 }) {
      Row() {
        Column({ space: 2 }) {
          Text('触控手势说明')
            .fontSize(18)
            .fontWeight(FontWeight.Bold)
            .fontColor('#FFFFFF')
          Text('可在串流菜单「输入」页或设置中随时切换触控模式')
            .fontSize(11.5)
            .fontColor('#96A7BF')
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Button('关闭')
          .height(30)
          .fontSize(12.5)
          .fontColor('#B1BDD1')
          .backgroundColor('#222C3E')
          .borderRadius(8)
          .padding({ left: 12, right: 12 })
          .onClick(() => {
            this.controller.close();
          })
      }
      .width('100%')

      Scroll() {
        Column({ space: 14 }) {
          this.GestureSection('触控板模式', 'Trackpad', TRACKPAD_GESTURES)
          this.GestureSection('直接触控模式', 'Direct-Touch', DIRECT_TOUCH_GESTURES)
        }
        .width('100%')
      }
      .constraintSize({ maxHeight: '62%' })
      .scrollBar(BarState.Off)

      Button('我知道了')
        .width('100%')
        .height(40)
        .fontSize(14)
        .fontWeight(FontWeight.Medium)
        .fontColor('#FFFFFF')
        .backgroundColor('#3261E7')
        .borderRadius(10)
        .onClick(() => {
          this.controller.close();
        })
    }
    .padding(18)
    .width('92%')
    .constraintSize({ maxWidth: 440, maxHeight: '90%' })
    .borderRadius(20)
    .backgroundColor('#F5181F2E')
    .backdropBlur(30)
    .border({ width: 1, color: '#2C374B' })
  }
}
