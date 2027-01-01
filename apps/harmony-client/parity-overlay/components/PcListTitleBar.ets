/*
 * PiuLink for HarmonyOS
 * PC 列表页面标题栏组件 (V6.6 Mobile Design Language)
 */
import { common, ConfigurationConstant } from '@kit.AbilityKit';
import { AppSpacing } from '../common/Theme';
import { AppNav } from '../common/AppNav';

/**
 * 标题栏配置
 */
export interface TitleBarConfig {
  /** 在线设备数量 */
  onlineCount: number;
  /** 总设备数量 */
  totalCount: number;
  /** 是否显示扫码导入入口 */
  showScanImport?: boolean;
  /** 关于按钮点击回调（可选，点击 Logo 区域可触发） */
  onAboutClick?: () => void;
  /** 扫码导入按钮点击回调 */
  onScanImport: () => void;
  /** 添加新连接按钮点击回调 */
  onAddComputer?: () => void;
  /** 设置按钮点击回调 */
  onSettings?: () => void;
  /** 设置按钮点击回调（兼容旧名） */
  onSettingsClick?: () => void;
}

/**
 * PC 列表标题栏
 */
@Component
export struct PcListTitleBar {
  @StorageProp('topSafeHeight') topSafeHeight: number = 56;
  // Avoid @Prop deep-cloning callback closures on HarmonyOS 7.0+; reactive counts
  // are passed as primitive @Prop fields while config holds plain callbacks.
  @Prop onlineCount: number = 0;
  @Prop totalCount: number = 0;
  config: TitleBarConfig = {
    onlineCount: 0,
    totalCount: 0,
    showScanImport: true,
    onScanImport: () => {},
    onAddComputer: () => {},
    onSettings: () => {}
  };
  @State private isDarkMode: boolean = false;

  aboutToAppear(): void {
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      this.isDarkMode = ctx?.config?.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
    } catch (_e) {
      this.isDarkMode = false;
    }
  }

  private cPaper(): string { return this.isDarkMode ? '#181F2E' : '#FFFFFF'; }
  private cSoft(): string { return this.isDarkMode ? '#222C3E' : '#F1F4F9'; }
  private cText(): string { return this.isDarkMode ? '#F0F4FF' : '#182238'; }
  private cSub(): string { return this.isDarkMode ? '#B1BDD1' : '#5D6C82'; }
  private cLine(): string { return this.isDarkMode ? '#2C374B' : '#E5EAF1'; }
  private cBlue(): string { return this.isDarkMode ? '#94B7FF' : '#3261E7'; }
  private cLive(): string { return this.isDarkMode ? '#63DFB6' : '#087F60'; }
  private cMint(): string { return this.isDarkMode ? '#13392F' : '#E2F6ED'; }

  build() {
    Row() {
      // 左侧：品牌图标 + PiuLink 标题 + 在线统计胶囊
      Row({ space: 10 }) {
        Stack({ alignContent: Alignment.Center }) {
          Image($r('app.media.app_icon'))
            .width(24)
            .height(24)
            .borderRadius(6)
            .objectFit(ImageFit.Cover)
        }
        .width(34)
        .height(34)
        .borderRadius(10)
        .backgroundColor(this.cPaper())
        .border({ width: 1, color: this.cLine() })
        .flexShrink(0)

        Column({ space: 2 }) {
          Text('PiuLink')
            .fontSize(21)
            .fontWeight(FontWeight.Bold)
            .fontColor(this.cText())
            .maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis })

          if ((this.totalCount ?? this.config?.totalCount ?? 0) > 0) {
            Row({ space: 5 }) {
              Ellipse()
                .width(6)
                .height(6)
                .fill('#16BB87')
              Text(`${this.onlineCount ?? this.config?.onlineCount ?? 0} 在线`)
                .fontSize(11)
                .fontWeight(FontWeight.Medium)
                .fontColor(this.cLive())
              Text(`· 共 ${this.totalCount ?? this.config?.totalCount ?? 0} 台`)
                .fontSize(11)
                .fontColor(this.cSub())
            }
            .padding({ left: 7, right: 7, top: 2, bottom: 2 })
            .borderRadius(7)
            .backgroundColor(this.cMint())
          }
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)
      }
      .alignItems(VerticalAlign.Center)
      .layoutWeight(1)
      .margin({ right: AppSpacing.Small })
      .onClick(() => {
        if (this.config.onAboutClick) {
          this.config.onAboutClick();
        }
      })

      // 右侧操作区：扫码 + 「+ 新连接」主按钮 + 设置
      Row({ space: 8 }) {
        if (this.config.showScanImport !== false) {
          Button({ type: ButtonType.Normal }) {
            Image($r('app.media.ic_scan'))
              .width(18)
              .height(18)
              .fillColor(this.cBlue())
          }
          .width(38)
          .height(38)
          .borderRadius(10)
          .backgroundColor(this.cPaper())
          .border({ width: 1, color: this.cLine() })
          .flexShrink(0)
          .onClick(() => {
            this.config.onScanImport();
          })
        }

        Row({ space: 4 }) {
          Text('+')
            .fontSize(15)
            .fontWeight(FontWeight.Bold)
            .fontColor('#FFFFFF')
          Text('新连接')
            .fontSize(13)
            .fontWeight(FontWeight.Medium)
            .fontColor('#FFFFFF')
        }
        .height(38)
        .padding({ left: 13, right: 13 })
        .justifyContent(FlexAlign.Center)
        .alignItems(VerticalAlign.Center)
        .borderRadius(10)
        .linearGradient({
          angle: 135,
          colors: [['#4473F2', 0.0], ['#3261E7', 1.0]]
        })
        .shadow(this.isDarkMode ? {
          radius: 10,
          color: '#441B45B5',
          offsetX: 0,
          offsetY: 3
        } : {
          radius: 8,
          color: '#2B3261E7',
          offsetX: 0,
          offsetY: 3
        })
        .flexShrink(0)
        .onClick(() => {
          if (this.config?.onAddComputer) {
            this.config.onAddComputer();
          } else {
            AppNav.push('AddPcPageV2');
          }
        })

        Button({ type: ButtonType.Normal }) {
          Image($r('app.media.ic_settings'))
            .width(18)
            .height(18)
            .fillColor(this.cText())
        }
        .width(38)
        .height(38)
        .borderRadius(10)
        .backgroundColor(this.cSoft())
        .border({ width: 1, color: this.cLine() })
        .flexShrink(0)
        .onClick(() => {
          if (this.config?.onSettings) {
            this.config.onSettings();
          } else if (this.config?.onSettingsClick) {
            this.config.onSettingsClick();
          } else {
            AppNav.push('SettingsPageV2');
          }
        })
      }
      .alignItems(VerticalAlign.Center)
    }
    .width('100%')
    .padding({
      left: 19,
      right: 16,
      top: this.topSafeHeight + 4,
      bottom: 12
    })
  }
}
