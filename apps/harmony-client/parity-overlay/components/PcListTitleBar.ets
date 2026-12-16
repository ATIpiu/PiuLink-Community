/*
 * PiuLink for HarmonyOS
 * PC 列表页面标题栏组件
 */
import { AppColors, AppSizes, AppSpacing } from '../common/Theme';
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
  @Prop config: TitleBarConfig = {
    onlineCount: 0,
    totalCount: 0,
    showScanImport: true,
    onScanImport: () => {},
    onAddComputer: () => {},
    onSettings: () => {}
  };

  build() {
    Row() {
      // 左侧：品牌图标 + PiuLink 标题 + 在线统计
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
        .backgroundColor(AppColors.Surface)
        .border({ width: 1, color: AppColors.CardBorder })
        .flexShrink(0)

        Column() {
          Text('PiuLink')
            .fontSize(AppSizes.FontHeadline)
            .fontWeight(FontWeight.Bold)
            .fontColor(AppColors.TextPrimary)
            .maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis })

          if (this.config.totalCount > 0) {
            Row({ space: 4 }) {
              Ellipse()
                .width(6)
                .height(6)
                .fill(AppColors.Online)
              Text(`${this.config.onlineCount} 在线`)
                .fontSize(11)
                .fontColor(AppColors.Online)
              Text(`/ ${this.config.totalCount} 台`)
                .fontSize(11)
                .fontColor(AppColors.TextSecondary)
            }
            .margin({ top: 2 })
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

      // 右侧操作区：扫码 + 「+ 新连接」胶囊 + 设置
      Row({ space: 8 }) {
        if (this.config.showScanImport !== false) {
          Button({ type: ButtonType.Circle }) {
            Image($r('app.media.ic_scan'))
              .width(18)
              .height(18)
              .fillColor(AppColors.Primary)
          }
          .width(36)
          .height(36)
          .backgroundColor(AppColors.Surface)
          .border({ width: 1, color: AppColors.CardBorder })
          .flexShrink(0)
          .onClick(() => {
            this.config.onScanImport();
          })
        }

        Row({ space: 4 }) {
          Text('+')
            .fontSize(15)
            .fontWeight(FontWeight.Bold)
            .fontColor(AppColors.TextOnPrimary)
          Text('新连接')
            .fontSize(13)
            .fontWeight(FontWeight.Medium)
            .fontColor(AppColors.TextOnPrimary)
        }
        .height(36)
        .padding({ left: 12, right: 12 })
        .justifyContent(FlexAlign.Center)
        .alignItems(VerticalAlign.Center)
        .borderRadius(18)
        .backgroundColor(AppColors.Primary)
        .flexShrink(0)
        .onClick(() => {
          if (this.config.onAddComputer) {
            this.config.onAddComputer();
          } else {
            AppNav.push('AddPcPageV2');
          }
        })

        Button({ type: ButtonType.Circle }) {
          Image($r('app.media.ic_settings'))
            .width(18)
            .height(18)
            .fillColor(AppColors.TextPrimary)
        }
        .width(36)
        .height(36)
        .backgroundColor(AppColors.Surface)
        .border({ width: 1, color: AppColors.CardBorder })
        .flexShrink(0)
        .onClick(() => {
          if (this.config.onSettings) {
            this.config.onSettings();
          } else if (this.config.onSettingsClick) {
            this.config.onSettingsClick();
          }
        })
      }
      .alignItems(VerticalAlign.Center)
    }
    .width('100%')
    .padding({
      left: AppSpacing.Large,
      right: AppSpacing.Large,
      top: this.topSafeHeight + 4,
      bottom: AppSpacing.Medium
    })
  }
}
