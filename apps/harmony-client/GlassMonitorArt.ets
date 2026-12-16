/*
 * PiuLink Matte Glass 3D Frosted Monitor Art
 * Mirrors the #p-window.p-android 3D glass monitor in the PiuLink Matte Glass prototype.
 */

@Component
export struct GlassMonitorArt {
  @StorageProp('piulinkTransparentEffect') transparentEffect: boolean = true;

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
            ? [['#B3FFFFFF', 0.0], ['#4DFFFFFF', 1.0]]
            : [['#DCE7E8', 0.0], ['#C9D7D9', 1.0]]
        })
        .border({ width: 0.5, color: '#80FFFFFF' })
        .shadow({
          radius: 10,
          color: '#1F1B282C',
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
            ? [['#21FFFFFF', 0.0], ['#85F9FFFF', 0.47], ['#28FFFFFF', 1.0]]
            : [['#CFDCDF', 0.0], ['#E2ECEE', 0.47], ['#CFDCDF', 1.0]]
        })
        .border({
          width: { left: 0.5, right: 0.5 },
          color: '#50FFFFFF'
        })

      // Frosted glass monitor screen
      Stack({ alignContent: Alignment.Center }) {
        if (this.transparentEffect) {
          Column()
            .width('100%')
            .height('100%')
            .borderRadius(15)
            .linearGradient({
              angle: 140,
              colors: [
                ['#52FFFFFF', 0.0],
                ['#1FEEF7F3', 0.65],
                ['#47FFFFFF', 1.0]
              ]
            })
            .backdropBlur(18)
            .border({ width: 1, color: '#E0FFFFFF' })
        } else {
          Column()
            .width('100%')
            .height('100%')
            .borderRadius(15)
            .backgroundColor('#DCE7E8')
            .border({ width: 1, color: '#C8D6D8' })
        }

        // Transparent vector link symbol floating on the glass
        SymbolGlyph($r('sys.symbol.link'))
          .fontSize(30)
          .fontColor(['#8C3A596A'])
      }
      .width(184)
      .height(117)
      .margin({ bottom: 29 })
      .borderRadius(15)
      .shadow({
        radius: 22,
        color: '#281F2D30',
        offsetX: 0,
        offsetY: 12
      })
    }
    .width(194)
    .height(146)
    .rotate({ y: 1, angle: -10 })
    .rotate({ x: 1, angle: 5 })
  }
}
