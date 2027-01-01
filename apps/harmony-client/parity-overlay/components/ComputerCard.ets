/*
 * Moonlight for HarmonyOS
 * Copyright (C) 2024-2025 Moonlight/AlkaidLab
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 */

import { common, ConfigurationConstant } from '@kit.AbilityKit';
import { ObservableComputer } from '../viewmodel/ComputerViewModel';
import { formatDisplayAddress } from '../model/ComputerInfo';
import { AppColors, AppSizes, AppSpacing, AppAnimation, AppShadows, StatusColors } from '../common/Theme';
import { LengthMetrics, ColorMetrics } from '@kit.ArkUI';

/**
 * 电脑卡片组件
 *
 * 功能特性：
 * - 显示电脑头像（boxArt）或默认图标
 * - 状态指示器（在线/离线/配对/游戏中）
 * - 快速串流按钮（在线且配对时显示）
 * - 触摸反馈动画
 * - 焦点支持（TV/键盘导航）
 * - 长按手势支持
 */
@Component
export struct ComputerCard {
  // ========== 必需属性 ==========
  @ObjectLink computer: ObservableComputer;
  /** 自定义设备备注（为空时回退显示 computer.name） */
  @Prop displayRemark: string = '';
  /** 是否偏好超级屏 */
  @Prop preferSuperScreen: boolean = false;

  // ========== 回调函数 ==========
  onTap: () => void = () => {};
  onLongPress: () => void = () => {};
  onQuickStream: () => void = () => {};  // 快速串流回调

  // ========== 私有状态 ==========
  @State private isDarkMode: boolean = false;
  @State private isPressed: boolean = false;
  @State private isHovered: boolean = false;
  @State private cardScale: number = 1;
  @State private boxArtLoadFailed: boolean = false;
  @State private quickStreamPressed: boolean = false;
  @State private quickStreamClicked: boolean = false;  // 标记快速串流按钮是否被点击
  @Prop @Watch('onOnlineTransitionChanged') onlineTransitionVersion: number = 0;
  @State private onlineHintActive: boolean = false;
  @State private onlinePulseScale: number = 0.45;
  @State private onlinePulseOpacity: number = 0;
  @State private onlineDotScale: number = 1;
  @State private onlineTextOffset: number = 0;
  @State private onlineTextOpacity: number = 1;
  private onlineHintResetTimer: number = -1;
  private onlineDotSettleTimer: number = -1;

  // ========== 常量定义 ==========
  private readonly AVATAR_SIZE: number = AppSizes.AvatarLarge;
  private readonly ICON_SIZE: number = 40;
  private readonly PRESS_SCALE: number = 0.98;

  // ========== 生命周期 ==========
  aboutToAppear() {
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      this.isDarkMode = ctx?.config?.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
    } catch (_e) {
      this.isDarkMode = false;
    }
    // 组件初始化时重置加载状态
    this.boxArtLoadFailed = false;
    this.consumePendingOnlineHint();
  }

  private cPaper(): string { return this.isDarkMode ? '#181F2E' : '#FFFFFF'; }
  private cSoft(): string { return this.isDarkMode ? '#222C3E' : '#F1F4F9'; }
  private cText(): string { return this.isDarkMode ? '#F0F4FF' : '#182238'; }
  private cSub(): string { return this.isDarkMode ? '#B1BDD1' : '#5D6C82'; }
  private cMute(): string { return this.isDarkMode ? '#96A7BF' : '#718096'; }
  private cLine(): string { return this.isDarkMode ? '#2C374B' : '#E5EAF1'; }
  private cBlue(): string { return this.isDarkMode ? '#94B7FF' : '#3261E7'; }
  private cTint(): string { return this.isDarkMode ? '#20365A' : '#EDF3FF'; }
  private cLive(): string { return this.isDarkMode ? '#63DFB6' : '#087F60'; }
  private cMint(): string { return this.isDarkMode ? '#13392F' : '#E2F6ED'; }
  private cWarn(): string { return this.isDarkMode ? '#FFC97E' : '#AB600C'; }
  private cSand(): string { return this.isDarkMode ? '#46331F' : '#FFF3DF'; }

  aboutToDisappear(): void {
    this.clearOnlineHintTimer();
  }

  // ========== 辅助方法 ==========

  /**
   * 获取 boxArt 图片源（本地路径需要加 file:// 前缀）
   */
  private getBoxArtSource(): string {
    const url = this.computer.boxArtUrl;
    if (!url) return '';
    if (url.startsWith('http')) return url;
    return 'file://' + url;
  }

  /**
   * 判断是否显示 boxArt 图片
   */
  private shouldShowBoxArt(): boolean {
    return !!this.computer.boxArtUrl && !this.boxArtLoadFailed;
  }

  /**
   * 获取状态指示点颜色
   */
  private getStatusDotColor(): string {
    if (!this.computer.isOnline) return '#A2AEBE';
    if (!this.computer.isPaired) return '#EBA440';
    if (this.computer.isGaming) return this.cBlue();
    return '#16BB87';
  }

  /**
   * 获取图片透明度（离线时半透明）
   */
  private getImageOpacity(): number {
    return this.computer.isOnline ? 1 : 0.5;
  }

  /**
   * 是否显示快速串流按钮
   */
  private canQuickStream(): boolean {
    return this.computer.isOnline && this.computer.isPaired;
  }

  private clearOnlineHintTimer(): void {
    if (this.onlineHintResetTimer !== -1) {
      clearTimeout(this.onlineHintResetTimer);
      this.onlineHintResetTimer = -1;
    }
    if (this.onlineDotSettleTimer !== -1) {
      clearTimeout(this.onlineDotSettleTimer);
      this.onlineDotSettleTimer = -1;
    }
  }

  private onOnlineTransitionChanged(): void {
    this.consumePendingOnlineHint();
  }

  private consumePendingOnlineHint(): void {
    if (!this.computer.shouldPlayOnlineTransition()) {
      return;
    }
    this.computer.markOnlineTransitionPlayed();
    this.playOnlineHint();
  }

  private playOnlineHint(): void {
    this.clearOnlineHintTimer();
    this.onlineHintActive = true;
    this.onlinePulseScale = 0.45;
    this.onlinePulseOpacity = 0.48;
    this.onlineDotScale = 0.76;
    this.onlineTextOffset = 6;
    this.onlineTextOpacity = 0;

    this.getUIContext().animateTo({ duration: 260, curve: Curve.EaseOut }, () => {
      this.onlineDotScale = 1.42;
      this.onlineTextOffset = 0;
      this.onlineTextOpacity = 1;
    });

    this.onlineDotSettleTimer = setTimeout(() => {
      this.onlineDotSettleTimer = -1;
      this.getUIContext().animateTo({ duration: 220, curve: Curve.EaseInOut }, () => {
        this.onlineDotScale = 1;
      });
    }, 260);

    this.getUIContext().animateTo({ duration: 1150, curve: Curve.EaseOut }, () => {
      this.onlinePulseScale = 3.4;
      this.onlinePulseOpacity = 0;
    });

    this.onlineHintResetTimer = setTimeout(() => {
      this.onlineHintActive = false;
      this.onlineDotScale = 1;
      this.onlineTextOffset = 0;
      this.onlineTextOpacity = 1;
      this.onlinePulseScale = 0.45;
      this.onlinePulseOpacity = 0;
      this.onlineHintResetTimer = -1;
    }, 1250);
  }

  private getOnlineHintPulseFill(): string {
    if (!this.computer.isPaired) {
      return 'rgba(255, 183, 77, 0.32)';
    }
    if (this.computer.isGaming) {
      return 'rgba(255, 112, 67, 0.30)';
    }
    return 'rgba(139, 195, 74, 0.30)';
  }

  private getOnlineHintShadowColor(): string {
    if (!this.computer.isPaired) {
      return 'rgba(255, 183, 77, 0.42)';
    }
    if (this.computer.isGaming) {
      return 'rgba(255, 112, 67, 0.36)';
    }
    return 'rgba(139, 195, 74, 0.38)';
  }

  private getCardBorderColor(): ResourceColor {
    if (this.isPressed || this.isHovered) {
      return this.cBlue();
    }
    if (this.onlineHintActive) {
      return this.getStatusDotColor();
    }
    return this.cLine();
  }

  private getCardShadow(): ShadowOptions {
    if (this.isPressed) {
      return {
        radius: 12,
        color: this.isDarkMode ? '#403261E7' : '#243261E7',
        offsetX: 0,
        offsetY: 2
      };
    }
    if (this.isHovered) {
      return {
        radius: 18,
        color: this.isDarkMode ? '#55040812' : '#1F3261E7',
        offsetX: 0,
        offsetY: 6
      };
    }
    if (this.onlineHintActive) {
      return {
        radius: 20,
        color: this.getOnlineHintShadowColor(),
        offsetX: 0,
        offsetY: 0
      };
    }
    if (this.isDarkMode) {
      return { radius: 14, color: '#52040812', offsetX: 0, offsetY: 5 };
    }
    return {
      radius: 9,
      color: '#0A162C53',
      offsetX: 0,
      offsetY: 3
    };
  }

  // ========== UI 构建器 ==========

  /**
   * 构建默认图标（有光泽的蓝色渐变块）
   */
  @Builder
  private DefaultIcon() {
    Column() {
      Image($r('app.media.ic_pc_default'))
        .width(this.ICON_SIZE - 8)
        .height(this.ICON_SIZE - 8)
        .objectFit(ImageFit.Contain)
        .fillColor('#FFFFFF')
        .opacity(this.computer.isOnline ? 1 : 0.72)
    }
    .width(this.AVATAR_SIZE)
    .height(this.AVATAR_SIZE)
    .borderRadius(14)
    .linearGradient({
      angle: 135,
      colors: this.computer.isOnline
        ? [['#5482FA', 0.0], ['#3261E7', 0.58], ['#244ECE', 1.0]]
        : (this.isDarkMode
          ? [['#2D3A52', 0.0], ['#1F293B', 1.0]]
          : [['#A8B7D1', 0.0], ['#8899B8', 1.0]])
    })
    .border({
      width: 0.5,
      color: this.computer.isOnline ? '#55FFFFFF' : '#26FFFFFF'
    })
    .shadow(this.computer.isOnline ? {
      radius: 8,
      color: this.isDarkMode ? '#401D3D99' : '#2E3261E7',
      offsetX: 0,
      offsetY: 3
    } : undefined)
    .justifyContent(FlexAlign.Center)
    .alignItems(HorizontalAlign.Center)
  }

  /**
   * 构建头像区域（带状态指示器）
   */
  @Builder
  private AvatarSection() {
    Stack() {
      // 头像内容
      if (this.shouldShowBoxArt()) {
        this.BoxArtWithFallback()
      } else {
        this.DefaultIcon()
      }
    }
    .width(this.AVATAR_SIZE)
    .height(this.AVATAR_SIZE)
    .borderRadius(12)
    .clip(true)
    .margin({ right: 14 })
  }

  /**
   * 构建带 fallback 的 BoxArt 图片
   */
  @Builder
  private BoxArtWithFallback() {
    Stack() {
      // 底层：默认图标作为 fallback
      this.DefaultIcon()

      // 顶层：BoxArt 图片
      Image(this.getBoxArtSource())
        .width(this.AVATAR_SIZE)
        .height(this.AVATAR_SIZE)
        .borderRadius(12)
        .objectFit(ImageFit.Cover)
        .opacity(this.getImageOpacity())
        .onError(() => {
          this.boxArtLoadFailed = true;
        })
    }
    .width(this.AVATAR_SIZE)
    .height(this.AVATAR_SIZE)
  }

  /** 状态文本颜色 */
  private getStatusTextColor(): string {
    if (!this.computer.isOnline) return this.cMute();
    if (!this.computer.isPaired) return this.cWarn();
    if (this.computer.isGaming) return this.cBlue();
    return this.cLive();
  }

  /** 获取展示名称：优先自定义备注，否则回退主机名 */
  private getDisplayName(): string {
    const trimmed = this.displayRemark.trim();
    return trimmed.length > 0 ? trimmed : this.computer.name;
  }

  /** 获取状态徽章文案 */
  private getStatusBadgeText(): string {
    if (!this.computer.isOnline) return '离线';
    if (!this.computer.isPaired) return '未配对';
    if (this.computer.isGaming) return '串流中';
    return '在线';
  }

  /** 获取状态徽章背景色 (V6.6 Mint / Sand / Tint / Soft) */
  private getStatusBadgeBg(): string {
    if (!this.computer.isOnline) return this.cSoft();
    if (!this.computer.isPaired) return this.cSand();
    if (this.computer.isGaming) return this.cTint();
    return this.cMint();
  }

  /**
   * 构建电脑信息区域
   */
  @Builder
  private InfoSection() {
    Column() {
      // 第一行：自定义备注（或主机名）+ 超级屏标签
      Row({ space: 6 }) {
        Text(this.getDisplayName())
          .fontSize(15.5)
          .fontWeight(FontWeight.Bold)
          .fontColor(this.computer.isOnline ? this.cText() : this.cSub())
          .maxLines(1)
          .textOverflow({ overflow: TextOverflow.Ellipsis })
          .layoutWeight(1)

        if (this.preferSuperScreen) {
          Text('超级屏')
            .fontSize(11)
            .fontWeight(FontWeight.Medium)
            .fontColor(this.cBlue())
            .padding({ left: 7, right: 7, top: 2, bottom: 2 })
            .borderRadius(7)
            .backgroundColor(this.cTint())
            .flexShrink(0)
        }
      }
      .width('100%')
      .alignItems(VerticalAlign.Center)

      // 若设置了自定义备注且与原主机名不同，显示副标题原名 + 地址
      Text(this.displayRemark.trim().length > 0 && this.displayRemark.trim() !== this.computer.name
        ? `${this.computer.name} · ${formatDisplayAddress(this.computer)}`
        : formatDisplayAddress(this.computer))
        .fontSize(12.5)
        .fontColor(this.cSub())
        .fontFamily('monospace')
        .maxLines(1)
        .textOverflow({ overflow: TextOverflow.MARQUEE })
        .margin({ top: 4 })

      // 第三行：状态徽章（在线 / 离线 / 串流中 / 未配对）
      Row({ space: 6 }) {
        Row({ space: 5 }) {
          this.OnlineStatusDot()
          Text(this.getStatusBadgeText())
            .fontSize(11.5)
            .fontWeight(FontWeight.Medium)
            .fontColor(this.getStatusTextColor())
            .opacity(this.onlineHintActive ? this.onlineTextOpacity : 1)
            .translate({ y: this.onlineHintActive ? this.onlineTextOffset : 0 })
        }
        .padding({ left: 6, right: 9, top: 3, bottom: 3 })
        .borderRadius(7)
        .backgroundColor(this.getStatusBadgeBg())
        .alignItems(VerticalAlign.Center)
      }
      .margin({ top: 8 })
    }
    .alignItems(HorizontalAlign.Start)
    .layoutWeight(1)
  }

  @Builder
  private OnlineStatusDot() {
    Stack({ alignContent: Alignment.Center }) {
      if (this.onlineHintActive && this.computer.isOnline) {
        Ellipse()
          .width(16)
          .height(16)
          .fill(this.getOnlineHintPulseFill())
          .opacity(this.onlinePulseOpacity)
          .scale({ x: this.onlinePulseScale, y: this.onlinePulseScale })
      }
      Ellipse()
        .width(7)
        .height(7)
        .fill(this.getStatusDotColor())
        .scale({ x: this.onlineHintActive ? this.onlineDotScale : 1, y: this.onlineHintActive ? this.onlineDotScale : 1 })
    }
    .width(14)
    .height(14)
  }

  /**
   * 构建快速串流按钮
   */
  @Builder
  private QuickStreamButton() {
    Column() {
      Image($r('app.media.ic_play'))
        .width(18)
        .height(18)
        .fillColor('#FFFFFF')
    }
    .width(40)
    .height(40)
    .borderRadius(12)
    .linearGradient({
      angle: 135,
      colors: this.quickStreamPressed
        ? [['#2B56D6', 0.0], ['#244ECE', 1.0]]
        : [['#4876F5', 0.0], ['#3261E7', 1.0]]
    })
    .justifyContent(FlexAlign.Center)
    .alignItems(HorizontalAlign.Center)
    .shadow({
      radius: this.quickStreamPressed ? 4 : 9,
      color: this.isDarkMode ? '#4A1B45B5' : '#2E3261E7',
      offsetX: 0,
      offsetY: 3
    })
    .scale({ x: this.quickStreamPressed ? 0.95 : 1, y: this.quickStreamPressed ? 0.95 : 1 })
    .animation({ duration: 100 })
    .onClick(() => {
      // 标记快速串流按钮被点击，防止触发卡片点击
      this.quickStreamClicked = true;
      this.onQuickStream();
    })
    .onTouch((event: TouchEvent) => {
      if (event.type === TouchType.Down) {
        this.quickStreamPressed = true;
        this.quickStreamClicked = false;
      } else if (event.type === TouchType.Up || event.type === TouchType.Cancel) {
        this.quickStreamPressed = false;
      }
    })
  }

  // ========== 主构建方法 ==========
  build() {
    Column() {
      if (this.isDarkMode) {
        // 深色主题卡片顶部 1px 高光
        Row()
          .width('100%')
          .height(1)
          .backgroundColor('#1FFFFFFF')
      }
      Row() {
        // 头像区域
        this.AvatarSection()

        // 信息区域
        this.InfoSection()

        // 快速串流按钮（仅在线且配对时显示）
        if (this.canQuickStream()) {
          this.QuickStreamButton()
        } else {
          // 箭头指示器
          Image($r('app.media.ic_arrow_right'))
            .width(AppSizes.IconMedium)
            .height(AppSizes.IconMedium)
            .fillColor(this.computer.isOnline ? this.cBlue() : this.cMute())
        }
      }
      .width('100%')
      .padding(16)
    }
    .width('100%')
    .clip(true)
    .backgroundColor(this.cPaper())
    .borderRadius(16)
    .borderWidth(1)
    .borderColor(this.getCardBorderColor())
    .shadow(this.getCardShadow())
    .translate({ y: this.isHovered && !this.isPressed ? -2 : 0 })
    .scale({ x: this.cardScale, y: this.cardScale })
    .animation({
      duration: AppAnimation.Fast,
      curve: AppAnimation.Spring
    })
    .onHover((hover: boolean) => {
      this.isHovered = hover;
    })
    // 焦点支持
    .focusable(true)
    .focusOnTouch(true)
    .focusBox({
      margin: LengthMetrics.vp(2),
      strokeColor: ColorMetrics.rgba(50, 97, 231, 1),
      strokeWidth: LengthMetrics.vp(2)
    })
    .onKeyEvent((event: KeyEvent) => {
      if (event.type === KeyType.Down) {
        // A键/回车 → 选择此电脑
        if (event.keyCode === 2054 || event.keyCode === 2050) {
          this.onTap();
          return true;
        }
        // 菜单键 → 长按菜单
        if (event.keyCode === 2051) {
          this.onLongPress();
          return true;
        }
      }
      return false;
    })
    // 触摸事件
    .onClick(() => {
      // 如果是快速串流按钮点击，不触发卡片点击
      if (this.quickStreamClicked) {
        this.quickStreamClicked = false;
        return;
      }
      this.onTap();
    })
    .onTouch((event: TouchEvent) => {
      if (event.type === TouchType.Down) {
        this.isPressed = true;
        this.cardScale = this.PRESS_SCALE;
        this.quickStreamClicked = false;  // 重置标记
      } else if (event.type === TouchType.Up || event.type === TouchType.Cancel) {
        this.isPressed = false;
        this.cardScale = 1;
      }
    })
    // 长按手势
    .gesture(
      LongPressGesture({ duration: 500 })
        .onAction(() => this.onLongPress())
    )
  }
}
