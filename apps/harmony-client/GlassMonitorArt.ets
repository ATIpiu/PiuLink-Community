/*
 * PiuLink V6.6 Frosted 3D Monitor Art
 */
import { common, ConfigurationConstant } from '@kit.AbilityKit';

@Component
export struct GlassMonitorArt {
  @StorageProp('piulinkTransparentEffect') transparentEffect: boolean = true;
  @State private isDarkMode: boolean = false;

  aboutToAppear(): void {
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      this.isDarkMode = ctx?.config?.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
    } catch (_e) {
      this.isDarkMode = false;
    }
  }

  build() {
    Stack({ alignContent: Alignment.Bottom }) {
      // Elliptical frosted foot
      Column()
        .width(82)
        .height(9)
        .borderRadius(9)
        .linearGradient({
          angle: 180,
          colors: this.transparentEffect
            ? (this.isDarkMode
              ? [['#992C374B', 0.0], ['#44181F2E', 1.0]]
              : [['#CCFFFFFF', 0.0], ['#66EDF3FF', 1.0]])
            : (this.isDarkMode
              ? [['#222C3E', 0.0], ['#181F2E', 1.0]]
              : [['#E5EAF1', 0.0], ['#D6DFEC', 1.0]])
        })
        .border({ width: 0.5, color: this.isDarkMode ? '#4094B7FF' : '#99FFFFFF' })
        .shadow({
          radius: 10,
          color: this.isDarkMode ? '#44050913' : '#18162C53',
          offsetX: 0,
          offsetY: 4
        })

      // Translucent neck
      Column()
        .width(28)
        .height(24)
        .margin({ bottom: 9 })
        .linearGradient({
          angle: 90,
          colors: this.transparentEffect
            ? (this.isDarkMode
              ? [['#3320365A', 0.0], ['#8094B7FF', 0.47], ['#3320365A', 1.0]]
              : [['#33EDF3FF', 0.0], ['#99FFFFFF', 0.47], ['#33EDF3FF', 1.0]])
            : (this.isDarkMode
              ? [['#222C3E', 0.0], ['#2C374B', 0.47], ['#222C3E', 1.0]]
              : [['#DCE3EE', 0.0], ['#EDF3FF', 0.47], ['#DCE3EE', 1.0]])
        })
        .border({
          width: { left: 0.5, right: 0.5 },
          color: this.isDarkMode ? '#4094B7FF' : '#66FFFFFF'
        })

      // Frosted glass monitor screen
      Stack({ alignContent: Alignment.Center }) {
        if (this.transparentEffect) {
          Column()
            .width('100%')
            .height('100%')
            .borderRadius(16)
            .linearGradient({
              angle: 140,
              colors: this.isDarkMode
                ? [
                    ['#B320365A', 0.0],
                    ['#8C181F2E', 0.62],
                    ['#99222C3E', 1.0]
                  ]
                : [
                    ['#CCFFFFFF', 0.0],
                    ['#99EDF3FF', 0.62],
                    ['#B3FFFFFF', 1.0]
                  ]
            })
            .backdropBlur(18)
            .border({ width: 1, color: this.isDarkMode ? '#5594B7FF' : '#E5EAF1' })
        } else {
          Column()
            .width('100%')
            .height('100%')
            .borderRadius(16)
            .backgroundColor(this.isDarkMode ? '#181F2E' : '#FFFFFF')
            .border({ width: 1, color: this.isDarkMode ? '#2C374B' : '#E5EAF1' })
        }

        // Vector link symbol floating on the glass
        SymbolGlyph($r('sys.symbol.link'))
          .fontSize(30)
          .fontColor([this.isDarkMode ? '#94B7FF' : '#315FDF'])
      }
      .width(184)
      .height(117)
      .margin({ bottom: 29 })
      .borderRadius(16)
      .shadow({
        radius: 20,
        color: this.isDarkMode ? '#44050913' : '#18162C53',
        offsetX: 0,
        offsetY: 10
      })
    }
    .width(194)
    .height(146)
    .rotate({ y: 1, angle: -10 })
    .rotate({ x: 1, angle: 5 })
  }
}
