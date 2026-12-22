#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>

extern uint64_t piulink_rust_start_assist(void);
extern void piulink_rust_cleanup_assist(void);

typedef NS_ENUM(NSInteger, PiuConnState) {
    PiuConnIdle = 0,
    PiuConnConnecting = 1,
    PiuConnConnected = 2,
    PiuConnDisconnected = 3,
    PiuConnError = 4,
};

typedef NS_ENUM(NSInteger, PiuBtnId) {
    PiuBtnNone = 0,
    PiuBtnStart = 1,
    PiuBtnDisconnect = 2,
    PiuBtnModalConfirm = 3,
    PiuBtnModalCancel = 4,
};

static NSColor *RGBA(uint8_t r, uint8_t g, uint8_t b, uint8_t a) {
    return [NSColor colorWithSRGBRed:r/255.0 green:g/255.0 blue:b/255.0 alpha:a/255.0];
}

#define COL_CANVAS_TOP     RGBA(0x16, 0x22, 0x2B, 255)
#define COL_CANVAS_BOT     RGBA(0x0E, 0x15, 0x1B, 255)
#define COL_CARD_BG        RGBA(0x16, 0x22, 0x2B, 255)
#define COL_CARD_SURF      RGBA(0x1C, 0x2A, 0x33, 255)
#define COL_CHIP_BG        RGBA(0x13, 0x1E, 0x26, 255)
#define COL_BORDER_HAIR    RGBA(0x30, 0x41, 0x4D, 255)
#define COL_BORDER_ELEV    RGBA(0x3E, 0x54, 0x63, 255)
#define COL_GLASS_HI       RGBA(0xFF, 0xFF, 0xFF, 24)

#define COL_GLACIER        RGBA(0x8E, 0xC5, 0xD0, 255)
#define COL_GLACIER_HOV    RGBA(0xA4, 0xD4, 0xDE, 255)
#define COL_GLACIER_PRS    RGBA(0x77, 0xB2, 0xBE, 255)
#define COL_ON_ACCENT      RGBA(0x0F, 0x1C, 0x22, 255)

#define COL_BTN_DIS_BG     RGBA(0x21, 0x31, 0x3B, 255)
#define COL_BTN_DIS_TXT    RGBA(0x6E, 0x85, 0x94, 255)
#define COL_BTN_SEC_BG     RGBA(0x1C, 0x2A, 0x33, 255)
#define COL_BTN_SEC_HOV    RGBA(0x25, 0x36, 0x42, 255)
#define COL_BTN_SEC_PRS    RGBA(0x15, 0x20, 0x27, 255)

#define COL_TEXT_PRI       RGBA(0xF1, 0xF5, 0xF9, 255)
#define COL_TEXT_SEC       RGBA(0xB8, 0xCB, 0xD9, 255)
#define COL_TEXT_MUTED     RGBA(0x7E, 0x95, 0xA6, 255)

#define COL_OK             RGBA(0x4A, 0xDE, 0x80, 255)
#define COL_OK_BG          RGBA(0x14, 0x33, 0x26, 255)
#define COL_OK_BDR         RGBA(0x24, 0x59, 0x40, 255)

#define COL_WARN           RGBA(0xFB, 0xBF, 0x24, 255)
#define COL_WARN_BG        RGBA(0x33, 0x2B, 0x14, 255)
#define COL_WARN_BDR       RGBA(0x59, 0x4B, 0x22, 255)

#define COL_DANGER         RGBA(0xF8, 0x71, 0x71, 255)
#define COL_DANGER_BG      RGBA(0x38, 0x1C, 0x20, 255)
#define COL_DANGER_HOV     RGBA(0x4B, 0x24, 0x2A, 255)
#define COL_DANGER_PRS     RGBA(0x2B, 0x14, 0x18, 255)
#define COL_DANGER_BDR     RGBA(0x6A, 0x31, 0x39, 255)

#define COL_MODAL_BACK     RGBA(0x0A, 0x10, 0x15, 208)

static NSFont *PiuFont(CGFloat size, BOOL bold) {
    NSFont *f = [NSFont fontWithName:(bold ? @"PingFangSC-Semibold" : @"PingFangSC-Regular") size:size];
    if (!f) {
        f = bold ? [NSFont boldSystemFontOfSize:size] : [NSFont systemFontOfSize:size];
    }
    return f;
}

@interface PiuLinkCanvasView : NSView
@property (nonatomic, copy) NSString *machineName;
@property (nonatomic, assign) PiuConnState connState;
@property (nonatomic, copy) NSString *statusDetail;
@property (nonatomic, assign) uint64_t currentGen;
@property (nonatomic, assign) BOOL showConfirmExitModal;
@property (nonatomic, assign) BOOL showErrorModal;
@property (nonatomic, copy) NSString *modalTitle;
@property (nonatomic, copy) NSString *modalBody;
@property (nonatomic, assign) PiuBtnId hovered;
@property (nonatomic, assign) PiuBtnId pressed;
@property (nonatomic, strong) NSTrackingArea *trackingArea;
@end

static PiuLinkCanvasView *g_canvas = nil;

@implementation PiuLinkCanvasView

- (BOOL)isFlipped { return YES; }

- (void)updateTrackingAreas {
    [super updateTrackingAreas];
    if (self.trackingArea) {
        [self removeTrackingArea:self.trackingArea];
    }
    self.trackingArea = [[NSTrackingArea alloc]
        initWithRect:self.bounds
             options:(NSTrackingMouseMoved | NSTrackingMouseEnteredAndExited | NSTrackingActiveAlways | NSTrackingInVisibleRect)
               owner:self
            userInfo:nil];
    [self addTrackingArea:self.trackingArea];
}

- (BOOL)startEnabled {
    return self.connState != PiuConnConnecting && self.connState != PiuConnConnected;
}

- (BOOL)hasModal {
    return self.showConfirmExitModal || self.showErrorModal;
}

- (void)computeStartRect:(NSRect *)startR disconnectRect:(NSRect *)discR modalCard:(NSRect *)mc modalPri:(NSRect *)mPri modalSec:(NSRect *)mSec hasSec:(BOOL *)hasSec {
    CGFloat w = self.bounds.size.width;
    CGFloat h = self.bounds.size.height;
    CGFloat pad = 24.0;
    CGFloat btnH = 44.0;
    CGFloat gap = 12.0;
    CGFloat btnW = (w - pad * 2.0 - gap) * 0.5;
    CGFloat btnY = h - pad - btnH;
    *startR = NSMakeRect(pad, btnY, btnW, btnH);
    *discR = NSMakeRect(pad + btnW + gap, btnY, btnW, btnH);

    CGFloat mw = 408.0;
    CGFloat mh = self.showConfirmExitModal ? 206.0 : 196.0;
    CGFloat mx = (w - mw) * 0.5;
    CGFloat my = (h - mh) * 0.5;
    *mc = NSMakeRect(mx, my, mw, mh);

    CGFloat mPad = 22.0;
    CGFloat mBtnH = 38.0;
    CGFloat mBtnY = my + mh - mPad - mBtnH;
    if (self.showConfirmExitModal) {
        CGFloat mGap = 10.0;
        CGFloat bw = (mw - mPad * 2.0 - mGap) * 0.5;
        *mSec = NSMakeRect(mx + mPad, mBtnY, bw, mBtnH);
        *mPri = NSMakeRect(mx + mPad + bw + mGap, mBtnY, bw, mBtnH);
        *hasSec = YES;
    } else {
        CGFloat bw = 132.0;
        *mPri = NSMakeRect(mx + mw - mPad - bw, mBtnY, bw, mBtnH);
        *mSec = NSZeroRect;
        *hasSec = NO;
    }
}

- (PiuBtnId)hitTestPoint:(NSPoint)pt {
    NSRect startR, discR, mc, mPri, mSec;
    BOOL hasSec = NO;
    [self computeStartRect:&startR disconnectRect:&discR modalCard:&mc modalPri:&mPri modalSec:&mSec hasSec:&hasSec];
    if ([self hasModal]) {
        if (NSPointInRect(pt, mPri)) return PiuBtnModalConfirm;
        if (hasSec && NSPointInRect(pt, mSec)) return PiuBtnModalCancel;
        return PiuBtnNone;
    }
    if ([self startEnabled] && NSPointInRect(pt, startR)) return PiuBtnStart;
    if (NSPointInRect(pt, discR)) return PiuBtnDisconnect;
    return PiuBtnNone;
}

- (void)drawGlassCard:(NSRect)r radius:(CGFloat)rad fill:(NSColor *)fill border:(NSColor *)border {
    NSBezierPath *p = [NSBezierPath bezierPathWithRoundedRect:r xRadius:rad yRadius:rad];
    [fill setFill];
    [p fill];
    [border setStroke];
    p.lineWidth = 1.0;
    [p stroke];

    CGFloat inset = MIN(rad, r.size.width * 0.25);
    NSBezierPath *hi = [NSBezierPath bezierPath];
    [hi moveToPoint:NSMakePoint(r.origin.x + inset, r.origin.y + 1.0)];
    [hi lineToPoint:NSMakePoint(r.origin.x + r.size.width - inset, r.origin.y + 1.0)];
    [COL_GLASS_HI setStroke];
    hi.lineWidth = 1.0;
    [hi stroke];
}

- (CGFloat)drawChipAt:(NSPoint)pt height:(CGFloat)h text:(NSString *)text font:(NSFont *)font fg:(NSColor *)fg bg:(NSColor *)bg border:(NSColor *)border {
    NSDictionary *attrs = @{NSFontAttributeName: font, NSForegroundColorAttributeName: fg};
    NSSize sz = [text sizeWithAttributes:attrs];
    CGFloat w = ceil(sz.width) + 20.0;
    NSRect r = NSMakeRect(pt.x, pt.y, w, h);
    NSBezierPath *p = [NSBezierPath bezierPathWithRoundedRect:r xRadius:8.0 yRadius:8.0];
    [bg setFill]; [p fill];
    [border setStroke]; p.lineWidth = 1.0; [p stroke];
    [text drawAtPoint:NSMakePoint(pt.x + 10.0, pt.y + (h - sz.height) * 0.5 - 0.5) withAttributes:attrs];
    return w;
}

- (void)drawRect:(NSRect)dirtyRect {
    CGFloat w = self.bounds.size.width;
    CGFloat h = self.bounds.size.height;
    CGFloat pad = 24.0;
    CGFloat contentW = w - pad * 2.0;

    NSGradient *grad = [[NSGradient alloc] initWithStartingColor:COL_CANVAS_TOP endingColor:COL_CANVAS_BOT];
    [grad drawInRect:self.bounds angle:90.0];

    // Header icon ">_"
    CGFloat iconSz = 42.0;
    NSRect iconR = NSMakeRect(pad, 22.0, iconSz, iconSz);
    NSBezierPath *ip = [NSBezierPath bezierPathWithRoundedRect:iconR xRadius:11.0 yRadius:11.0];
    [COL_CARD_SURF setFill]; [ip fill];
    [COL_GLACIER setStroke]; ip.lineWidth = 1.2; [ip stroke];

    NSBezierPath *glyph = [NSBezierPath bezierPath];
    CGFloat cx = iconR.origin.x + iconSz * 0.28;
    CGFloat cy = iconR.origin.y + iconSz * 0.36;
    CGFloat cw = iconSz * 0.22;
    CGFloat ch = iconSz * 0.28;
    [glyph moveToPoint:NSMakePoint(cx, cy)];
    [glyph lineToPoint:NSMakePoint(cx + cw, cy + ch * 0.5)];
    [glyph lineToPoint:NSMakePoint(cx, cy + ch)];
    [glyph moveToPoint:NSMakePoint(cx + cw + 4.0, cy + ch)];
    [glyph lineToPoint:NSMakePoint(iconR.origin.x + iconSz * 0.74, cy + ch)];
    [COL_GLACIER setStroke];
    glyph.lineWidth = 2.0;
    glyph.lineCapStyle = NSLineCapStyleRound;
    [glyph stroke];

    CGFloat tx = pad + iconSz + 14.0;
    [@"PiuLink 远程终端协助" drawAtPoint:NSMakePoint(tx, 21.0)
                        withAttributes:@{NSFontAttributeName: PiuFont(19.0, YES), NSForegroundColorAttributeName: COL_TEXT_PRI}];
    [@"独立临时协助通道 · 退出即销毁 · 不安装后台服务" drawAtPoint:NSMakePoint(tx, 48.0)
                                                 withAttributes:@{NSFontAttributeName: PiuFont(11.5, NO), NSForegroundColorAttributeName: COL_TEXT_MUTED}];

    // Status card
    NSRect statusCard = NSMakeRect(pad, 82.0, contentW, 148.0);
    [self drawGlassCard:statusCard radius:18.0 fill:COL_CARD_BG border:COL_BORDER_HAIR];

    NSString *pillText = @"未连接";
    NSColor *pillFg = COL_TEXT_SEC, *pillBg = COL_CARD_SURF, *pillBdr = COL_BORDER_HAIR;
    if (self.connState == PiuConnConnecting) {
        pillText = @"正在建立加密通道...";
        pillFg = COL_WARN; pillBg = COL_WARN_BG; pillBdr = COL_WARN_BDR;
    } else if (self.connState == PiuConnConnected) {
        pillText = @"已连接 · 等待协助人员接入";
        pillFg = COL_OK; pillBg = COL_OK_BG; pillBdr = COL_OK_BDR;
    } else if (self.connState == PiuConnDisconnected) {
        pillText = @"已断开";
        pillFg = COL_DANGER; pillBg = COL_DANGER_BG; pillBdr = COL_DANGER_BDR;
    } else if (self.connState == PiuConnError) {
        pillText = @"启动失败";
        pillFg = COL_DANGER; pillBg = COL_DANGER_BG; pillBdr = COL_DANGER_BDR;
    }

    NSDictionary *pillAttrs = @{NSFontAttributeName: PiuFont(12.0, YES), NSForegroundColorAttributeName: pillFg};
    NSSize pillSz = [pillText sizeWithAttributes:pillAttrs];
    CGFloat pillH = 26.0;
    CGFloat pillW = ceil(pillSz.width) + 34.0;
    NSRect pillR = NSMakeRect(statusCard.origin.x + 18.0, statusCard.origin.y + 16.0, pillW, pillH);
    NSBezierPath *pp = [NSBezierPath bezierPathWithRoundedRect:pillR xRadius:pillH * 0.5 yRadius:pillH * 0.5];
    [pillBg setFill]; [pp fill];
    [pillBdr setStroke]; pp.lineWidth = 1.0; [pp stroke];
    NSBezierPath *dot = [NSBezierPath bezierPathWithOvalInRect:NSMakeRect(pillR.origin.x + 10.0, pillR.origin.y + pillH * 0.5 - 3.5, 7.0, 7.0)];
    [pillFg setFill]; [dot fill];
    [pillText drawAtPoint:NSMakePoint(pillR.origin.x + 22.0, pillR.origin.y + (pillH - pillSz.height) * 0.5 - 0.5) withAttributes:pillAttrs];

    NSDictionary *protoAttrs = @{NSFontAttributeName: PiuFont(11.0, NO), NSForegroundColorAttributeName: COL_TEXT_MUTED};
    NSString *proto = @"TLS 1.3 · 零驻留";
    NSSize protoSz = [proto sizeWithAttributes:protoAttrs];
    [proto drawAtPoint:NSMakePoint(statusCard.origin.x + statusCard.size.width - 18.0 - protoSz.width, statusCard.origin.y + 21.0) withAttributes:protoAttrs];

    // Chips
    CGFloat chipY = statusCard.origin.y + 54.0;
    CGFloat chipX = statusCard.origin.x + 18.0;
    chipX += [self drawChipAt:NSMakePoint(chipX, chipY) height:26.0 text:[NSString stringWithFormat:@"本机：%@", self.machineName ?: @"Mac"] font:PiuFont(11.5, NO) fg:COL_TEXT_PRI bg:COL_CHIP_BG border:COL_BORDER_HAIR] + 8.0;
    chipX += [self drawChipAt:NSMakePoint(chipX, chipY) height:26.0 text:@"macOS 临时通道" font:PiuFont(11.5, NO) fg:COL_GLACIER bg:COL_CHIP_BG border:COL_BORDER_HAIR] + 8.0;
    [self drawChipAt:NSMakePoint(chipX, chipY) height:26.0 text:@"当前用户终端" font:PiuFont(11.5, NO) fg:COL_TEXT_SEC bg:COL_CHIP_BG border:COL_BORDER_HAIR];

    NSMutableParagraphStyle *ps = [[NSMutableParagraphStyle alloc] init];
    ps.lineSpacing = 3.0;
    [self.statusDetail drawInRect:NSMakeRect(statusCard.origin.x + 18.0, statusCard.origin.y + 92.0, statusCard.size.width - 36.0, 44.0)
                   withAttributes:@{NSFontAttributeName: PiuFont(12.0, NO), NSForegroundColorAttributeName: COL_TEXT_SEC, NSParagraphStyleAttributeName: ps}];

    // Security card
    NSRect noticeCard = NSMakeRect(pad, 244.0, contentW, 174.0);
    [self drawGlassCard:noticeCard radius:18.0 fill:COL_CARD_SURF border:COL_BORDER_HAIR];
    NSBezierPath *warnDot = [NSBezierPath bezierPathWithOvalInRect:NSMakeRect(noticeCard.origin.x + 18.0, noticeCard.origin.y + 20.0, 8.0, 8.0)];
    [COL_WARN setFill]; [warnDot fill];
    [@"安全与授权说明" drawAtPoint:NSMakePoint(noticeCard.origin.x + 32.0, noticeCard.origin.y + 14.0)
                   withAttributes:@{NSFontAttributeName: PiuFont(13.5, YES), NSForegroundColorAttributeName: COL_TEXT_PRI}];
    NSString *guardTag = @"点击开始即授权";
    NSDictionary *guardAttrs = @{NSFontAttributeName: PiuFont(11.0, NO), NSForegroundColorAttributeName: COL_WARN};
    NSSize gSz = [guardTag sizeWithAttributes:guardAttrs];
    [guardTag drawAtPoint:NSMakePoint(noticeCard.origin.x + noticeCard.size.width - 18.0 - gSz.width, noticeCard.origin.y + 16.0) withAttributes:guardAttrs];

    NSArray<NSString *> *steps = @[
        @"远程终端（zsh / bash）可查看系统数据并修改系统配置。",
        @"点击「开始远程协助」即建立加密通道并直接允许协助方接入终端，无需二次弹窗确认。",
        @"点击「立即断开并退出」或关闭窗口后，会话立即终止且不留任何驻留。"
    ];
    CGFloat sy = noticeCard.origin.y + 46.0;
    for (NSUInteger i = 0; i < steps.count; i++) {
        NSRect badgeR = NSMakeRect(noticeCard.origin.x + 18.0, sy + 1.0, 18.0, 18.0);
        NSBezierPath *bp = [NSBezierPath bezierPathWithOvalInRect:badgeR];
        [COL_CHIP_BG setFill]; [bp fill];
        [COL_BORDER_ELEV setStroke]; bp.lineWidth = 1.0; [bp stroke];
        NSString *num = [NSString stringWithFormat:@"%lu", (unsigned long)(i + 1)];
        NSDictionary *na = @{NSFontAttributeName: PiuFont(11.0, YES), NSForegroundColorAttributeName: COL_GLACIER};
        NSSize ns = [num sizeWithAttributes:na];
        [num drawAtPoint:NSMakePoint(badgeR.origin.x + (18.0 - ns.width) * 0.5, badgeR.origin.y + (18.0 - ns.height) * 0.5 - 0.5) withAttributes:na];
        [steps[i] drawInRect:NSMakeRect(noticeCard.origin.x + 44.0, sy, noticeCard.size.width - 62.0, 36.0)
              withAttributes:@{NSFontAttributeName: PiuFont(11.8, NO), NSForegroundColorAttributeName: COL_TEXT_SEC, NSParagraphStyleAttributeName: ps}];
        sy += 38.0;
    }

    NSRect startR, discR, mc, mPri, mSec;
    BOOL hasSec = NO;
    [self computeStartRect:&startR disconnectRect:&discR modalCard:&mc modalPri:&mPri modalSec:&mSec hasSec:&hasSec];

    NSBezierPath *div = [NSBezierPath bezierPath];
    [div moveToPoint:NSMakePoint(pad, startR.origin.y - 14.0)];
    [div lineToPoint:NSMakePoint(w - pad, startR.origin.y - 14.0)];
    [COL_BORDER_HAIR setStroke]; div.lineWidth = 1.0; [div stroke];

    // Primary Start Button
    NSColor *startBg = ![self startEnabled] ? COL_BTN_DIS_BG : (self.pressed == PiuBtnStart ? COL_GLACIER_PRS : (self.hovered == PiuBtnStart ? COL_GLACIER_HOV : COL_GLACIER));
    NSColor *startFg = [self startEnabled] ? COL_ON_ACCENT : COL_BTN_DIS_TXT;
    NSBezierPath *sp = [NSBezierPath bezierPathWithRoundedRect:startR xRadius:12.0 yRadius:12.0];
    [startBg setFill]; [sp fill];
    if (![self startEnabled]) { [COL_BORDER_HAIR setStroke]; sp.lineWidth = 1.0; [sp stroke]; }
    NSDictionary *sa = @{NSFontAttributeName: PiuFont(13.5, YES), NSForegroundColorAttributeName: startFg};
    NSSize ss = [@"开始远程协助" sizeWithAttributes:sa];
    [@"开始远程协助" drawAtPoint:NSMakePoint(startR.origin.x + (startR.size.width - ss.width) * 0.5, startR.origin.y + (startR.size.height - ss.height) * 0.5) withAttributes:sa];

    // Disconnect Button
    BOOL isActive = (self.connState == PiuConnConnected || self.connState == PiuConnConnecting);
    NSColor *dBg = isActive ? (self.pressed == PiuBtnDisconnect ? COL_DANGER_PRS : (self.hovered == PiuBtnDisconnect ? COL_DANGER_HOV : COL_DANGER_BG))
                            : (self.pressed == PiuBtnDisconnect ? COL_BTN_SEC_PRS : (self.hovered == PiuBtnDisconnect ? COL_BTN_SEC_HOV : COL_BTN_SEC_BG));
    NSColor *dBdr = isActive ? COL_DANGER : COL_BORDER_HAIR;
    NSColor *dFg  = isActive ? COL_DANGER : COL_TEXT_PRI;
    NSBezierPath *dp = [NSBezierPath bezierPathWithRoundedRect:discR xRadius:12.0 yRadius:12.0];
    [dBg setFill]; [dp fill];
    [dBdr setStroke]; dp.lineWidth = 1.0; [dp stroke];
    NSDictionary *da = @{NSFontAttributeName: PiuFont(13.5, YES), NSForegroundColorAttributeName: dFg};
    NSSize ds = [@"立即断开并退出" sizeWithAttributes:da];
    [@"立即断开并退出" drawAtPoint:NSMakePoint(discR.origin.x + (discR.size.width - ds.width) * 0.5, discR.origin.y + (discR.size.height - ds.height) * 0.5) withAttributes:da];

    // Modal overlay
    if ([self hasModal]) {
        [COL_MODAL_BACK setFill];
        NSRectFillUsingOperation(self.bounds, NSCompositingOperationSourceOver);
        [self drawGlassCard:mc radius:20.0 fill:COL_CARD_SURF border:COL_BORDER_ELEV];

        NSString *mTitle = self.showConfirmExitModal ? @"确认断开远程协助？" : (self.modalTitle ?: @"提示");
        NSString *mBody  = self.showConfirmExitModal ? @"当前协助通道仍处于活动状态。\n退出后将立即终止临时通道并清理所有临时文件，不留任何后台驻留。" : (self.modalBody ?: @"");
        NSString *mPriLbl = self.showConfirmExitModal ? @"确认断开并退出" : @"我知道了";
        BOOL isDanger = self.showConfirmExitModal;

        NSBezierPath *mb = [NSBezierPath bezierPathWithOvalInRect:NSMakeRect(mc.origin.x + 22.0, mc.origin.y + 27.0, 9.0, 9.0)];
        [(isDanger ? COL_DANGER : COL_WARN) setFill]; [mb fill];
        [mTitle drawAtPoint:NSMakePoint(mc.origin.x + 38.0, mc.origin.y + 22.0)
             withAttributes:@{NSFontAttributeName: PiuFont(15.0, YES), NSForegroundColorAttributeName: COL_TEXT_PRI}];
        [mBody drawInRect:NSMakeRect(mc.origin.x + 22.0, mc.origin.y + 56.0, mc.size.width - 44.0, 84.0)
           withAttributes:@{NSFontAttributeName: PiuFont(12.5, NO), NSForegroundColorAttributeName: COL_TEXT_SEC, NSParagraphStyleAttributeName: ps}];

        if (hasSec) {
            NSColor *sBg = self.pressed == PiuBtnModalCancel ? COL_BTN_SEC_PRS : (self.hovered == PiuBtnModalCancel ? COL_BTN_SEC_HOV : COL_CARD_BG);
            NSBezierPath *sp2 = [NSBezierPath bezierPathWithRoundedRect:mSec xRadius:12.0 yRadius:12.0];
            [sBg setFill]; [sp2 fill];
            [COL_BORDER_HAIR setStroke]; sp2.lineWidth = 1.0; [sp2 stroke];
            NSDictionary *sa2 = @{NSFontAttributeName: PiuFont(13.0, YES), NSForegroundColorAttributeName: COL_TEXT_PRI};
            NSSize ss2 = [@"继续保持" sizeWithAttributes:sa2];
            [@"继续保持" drawAtPoint:NSMakePoint(mSec.origin.x + (mSec.size.width - ss2.width) * 0.5, mSec.origin.y + (mSec.size.height - ss2.height) * 0.5) withAttributes:sa2];
        }

        NSColor *pBg = isDanger ? (self.pressed == PiuBtnModalConfirm ? COL_DANGER_PRS : (self.hovered == PiuBtnModalConfirm ? COL_DANGER_HOV : COL_DANGER_BG))
                                : (self.pressed == PiuBtnModalConfirm ? COL_GLACIER_PRS : (self.hovered == PiuBtnModalConfirm ? COL_GLACIER_HOV : COL_GLACIER));
        NSColor *pBdr = isDanger ? COL_DANGER : COL_GLACIER;
        NSColor *pFg  = isDanger ? COL_DANGER : COL_ON_ACCENT;
        NSBezierPath *pp2 = [NSBezierPath bezierPathWithRoundedRect:mPri xRadius:12.0 yRadius:12.0];
        [pBg setFill]; [pp2 fill];
        [pBdr setStroke]; pp2.lineWidth = 1.0; [pp2 stroke];
        NSDictionary *pa2 = @{NSFontAttributeName: PiuFont(13.0, YES), NSForegroundColorAttributeName: pFg};
        NSSize ps2 = [mPriLbl sizeWithAttributes:pa2];
        [mPriLbl drawAtPoint:NSMakePoint(mPri.origin.x + (mPri.size.width - ps2.width) * 0.5, mPri.origin.y + (mPri.size.height - ps2.height) * 0.5) withAttributes:pa2];
    }
}

- (void)handleAction:(PiuBtnId)btn {
    if (btn == PiuBtnStart && [self startEnabled]) {
        self.connState = PiuConnConnecting;
        self.statusDetail = @"正在初始化并连接加密协助通道，请稍候...";
        [self setNeedsDisplay:YES];
        uint64_t gen = piulink_rust_start_assist();
        if (gen > 0) {
            self.currentGen = gen;
        }
    } else if (btn == PiuBtnDisconnect) {
        if (self.connState == PiuConnConnected || self.connState == PiuConnConnecting) {
            self.showConfirmExitModal = YES;
            self.hovered = PiuBtnNone;
            self.pressed = PiuBtnNone;
            [self setNeedsDisplay:YES];
        } else {
            piulink_rust_cleanup_assist();
            [NSApp terminate:nil];
        }
    } else if (btn == PiuBtnModalConfirm) {
        if (self.showConfirmExitModal) {
            self.showConfirmExitModal = NO;
            piulink_rust_cleanup_assist();
            [NSApp terminate:nil];
        } else if (self.showErrorModal) {
            self.showErrorModal = NO;
            [self setNeedsDisplay:YES];
        }
    } else if (btn == PiuBtnModalCancel) {
        self.showConfirmExitModal = NO;
        self.showErrorModal = NO;
        [self setNeedsDisplay:YES];
    }
}

- (void)mouseMoved:(NSEvent *)event {
    NSPoint pt = [self convertPoint:event.locationInWindow fromView:nil];
    PiuBtnId next = [self hitTestPoint:pt];
    if (next != self.hovered) {
        self.hovered = next;
        [(next != PiuBtnNone ? [NSCursor pointingHandCursor] : [NSCursor arrowCursor]) set];
        [self setNeedsDisplay:YES];
    }
}

- (void)mouseExited:(NSEvent *)event {
    if (self.hovered != PiuBtnNone) {
        self.hovered = PiuBtnNone;
        [[NSCursor arrowCursor] set];
        [self setNeedsDisplay:YES];
    }
}

- (void)mouseDown:(NSEvent *)event {
    NSPoint pt = [self convertPoint:event.locationInWindow fromView:nil];
    self.pressed = [self hitTestPoint:pt];
    [self setNeedsDisplay:YES];
}

- (void)mouseUp:(NSEvent *)event {
    NSPoint pt = [self convertPoint:event.locationInWindow fromView:nil];
    PiuBtnId hit = [self hitTestPoint:pt];
    PiuBtnId wasPressed = self.pressed;
    self.pressed = PiuBtnNone;
    [self setNeedsDisplay:YES];
    if (wasPressed != PiuBtnNone && wasPressed == hit) {
        [self handleAction:hit];
    }
}

@end

@interface PiuLinkAppDelegate : NSObject <NSApplicationDelegate, NSWindowDelegate>
@property (nonatomic, strong) NSWindow *window;
@end

@implementation PiuLinkAppDelegate
- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)sender { return YES; }
- (BOOL)windowShouldClose:(NSWindow *)sender {
    if (g_canvas && (g_canvas.connState == PiuConnConnected || g_canvas.connState == PiuConnConnecting)) {
        g_canvas.showConfirmExitModal = YES;
        [g_canvas setNeedsDisplay:YES];
        return NO;
    }
    piulink_rust_cleanup_assist();
    return YES;
}
- (void)applicationWillTerminate:(NSNotification *)notification {
    piulink_rust_cleanup_assist();
}
@end

void piulink_ui_on_connected(uint64_t gen) {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (g_canvas && g_canvas.currentGen == gen && g_canvas.connState == PiuConnConnecting) {
            g_canvas.connState = PiuConnConnected;
            g_canvas.statusDetail = @"通道已就绪并已授权。协助方可直接接入终端进行排查，随时可点击下方断开。";
            [g_canvas setNeedsDisplay:YES];
        }
    });
}

void piulink_ui_on_exited(uint64_t gen, int32_t code) {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (g_canvas && g_canvas.currentGen == gen) {
            g_canvas.connState = PiuConnDisconnected;
            g_canvas.statusDetail = (code == 0)
                ? @"协助通道已关闭，未保留任何后台驻留。"
                : [NSString stringWithFormat:@"底层通道已退出（退出码：%d），未保留任何后台驻留。", code];
            [g_canvas setNeedsDisplay:YES];
        }
    });
}

void piulink_ui_show_error(const char *title, const char *message) {
    NSString *t = title ? [NSString stringWithUTF8String:title] : @"错误";
    NSString *m = message ? [NSString stringWithUTF8String:message] : @"操作失败";
    dispatch_async(dispatch_get_main_queue(), ^{
        if (g_canvas) {
            g_canvas.connState = PiuConnError;
            g_canvas.modalTitle = t;
            g_canvas.modalBody = m;
            g_canvas.showErrorModal = YES;
            [g_canvas setNeedsDisplay:YES];
        }
    });
}

int32_t piulink_macos_run(const char *machine_name, int32_t preview_mode) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        [NSApp setAppearance:[NSAppearance appearanceNamed:NSAppearanceNameDarkAqua]];

        PiuLinkAppDelegate *delegate = [[PiuLinkAppDelegate alloc] init];
        [NSApp setDelegate:delegate];

        NSRect frame = NSMakeRect(0, 0, 540, 508);
        NSWindowStyleMask style = NSWindowStyleMaskTitled | NSWindowStyleMaskClosable | NSWindowStyleMaskMiniaturizable;
        NSWindow *win = [[NSWindow alloc] initWithContentRect:frame styleMask:style backing:NSBackingStoreBuffered defer:NO];
        win.title = @"PiuLink 远程终端协助";
        win.backgroundColor = COL_CANVAS_BOT;
        win.appearance = [NSAppearance appearanceNamed:NSAppearanceNameDarkAqua];
        win.delegate = delegate;
        [win center];

        PiuLinkCanvasView *canvas = [[PiuLinkCanvasView alloc] initWithFrame:frame];
        canvas.machineName = machine_name ? [NSString stringWithUTF8String:machine_name] : @"Mac";
        if (preview_mode) {
            canvas.connState = PiuConnConnected;
            canvas.statusDetail = @"通道已就绪。协助方请求终端时将弹出确认窗口。";
        } else {
            canvas.connState = PiuConnIdle;
            canvas.statusDetail = @"服务器：47.93.41.226（TLS 1.3 加密通道）";
        }
        g_canvas = canvas;
        win.contentView = canvas;
        delegate.window = win;

        [win makeKeyAndOrderFront:nil];
        [NSApp activateIgnoringOtherApps:YES];
        [NSApp run];
    }
    return 0;
}
