#import <UIKit/UIKit.h>

static inline UIColor *PLAndroidColor(uint32_t light, uint32_t dark) {
    return [UIColor colorWithDynamicProvider:^UIColor *(UITraitCollection *traits) {
        uint32_t rgb = traits.userInterfaceStyle == UIUserInterfaceStyleDark ? dark : light;
        return [UIColor colorWithRed:((rgb >> 16) & 255) / 255.0
                               green:((rgb >> 8) & 255) / 255.0
                                blue:(rgb & 255) / 255.0 alpha:1];
    }];
}

static inline NSString *PLClientText(NSString *english, NSString *chinese) {
    return [NSLocale.preferredLanguages.firstObject hasPrefix:@"zh"] ? chinese : english;
}

static inline UIColor *PLClientCanvas(void) { return PLAndroidColor(0xF3F4F6, 0x101113); }
static inline UIColor *PLClientSurface(void) { return PLAndroidColor(0xFFFFFF, 0x1C1E22); }
static inline UIColor *PLClientRail(void) { return PLAndroidColor(0xECEEF1, 0x151619); }
static inline UIColor *PLClientControl(void) { return PLAndroidColor(0xE8EAEE, 0x2A2C32); }
static inline UIColor *PLClientInk(void) { return PLAndroidColor(0x141517, 0xF4F4F6); }
static inline UIColor *PLClientMuted(void) { return PLAndroidColor(0x57585E, 0x9E9FA7); }
static inline UIColor *PLClientAccent(void) { return PLAndroidColor(0x18191C, 0xF2F2F5); }
static inline UIColor *PLClientOnAccent(void) { return PLAndroidColor(0xFFFFFF, 0x141517); }
static inline UIColor *PLClientOnline(void) { return PLAndroidColor(0x167938, 0x30D158); }

static inline void PLBentoSurface(UIView *view, UIColor *fill) {
    view.backgroundColor = fill;
    view.layer.cornerRadius = 18;
    view.layer.cornerCurve = kCACornerCurveContinuous;
    view.layer.borderWidth = 1;
    view.layer.borderColor = [UIColor colorWithWhite:0.5 alpha:0.24].CGColor;
    view.clipsToBounds = YES;
}

static inline void PLAnimateBentoEntrance(UIView *view, NSTimeInterval duration, CGFloat offset) {
    if (UIAccessibilityIsReduceMotionEnabled() || !view.window) return;
    view.transform = CGAffineTransformMakeTranslation(0, offset);
    view.alpha = 0.8;
    [UIView animateWithDuration:duration delay:0 usingSpringWithDamping:0.9
         initialSpringVelocity:0.35 options:UIViewAnimationOptionBeginFromCurrentState | UIViewAnimationOptionAllowUserInteraction
         animations:^{
        view.alpha = 1;
        view.transform = CGAffineTransformIdentity;
    } completion:nil];
}

static inline UIButton *PLClientButton(NSString *title, NSString *symbol, BOOL primary) {
    UIButtonConfiguration *configuration = UIButtonConfiguration.filledButtonConfiguration;
    configuration.title = title;
    configuration.image = [UIImage systemImageNamed:symbol];
    configuration.imagePadding = 8;
    configuration.baseBackgroundColor = primary ? PLClientAccent() : PLClientControl();
    configuration.baseForegroundColor = primary ? PLClientOnAccent() : PLClientInk();
    configuration.cornerStyle = UIButtonConfigurationCornerStyleMedium;
    configuration.contentInsets = NSDirectionalEdgeInsetsMake(10, 14, 10, 14);
    UIButton *button = [UIButton buttonWithConfiguration:configuration primaryAction:nil];
    [button.heightAnchor constraintGreaterThanOrEqualToConstant:44].active = YES;
    return button;
}
