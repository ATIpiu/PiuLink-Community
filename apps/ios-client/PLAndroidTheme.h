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

static inline UIColor *PLClientAlphaColor(uint32_t lightARGB, uint32_t darkARGB) {
    return [UIColor colorWithDynamicProvider:^UIColor *(UITraitCollection *traits) {
        uint32_t argb = traits.userInterfaceStyle == UIUserInterfaceStyleDark ? darkARGB : lightARGB;
        return [UIColor colorWithRed:((argb >> 16) & 255) / 255.0
                               green:((argb >> 8) & 255) / 255.0
                                blue:(argb & 255) / 255.0
                               alpha:((argb >> 24) & 255) / 255.0];
    }];
}

static inline UIColor *PLClientCanvas(void) { return PLAndroidColor(0xF5F7FB, 0x0E1420); }
static inline UIColor *PLClientSurface(void) { return PLAndroidColor(0xFFFFFF, 0x181F2E); }
static inline UIColor *PLClientRail(void) { return PLAndroidColor(0xF1F4F9, 0x181F2E); }
static inline UIColor *PLClientControl(void) { return PLAndroidColor(0xF1F4F9, 0x222C3E); }
static inline UIColor *PLClientInk(void) { return PLAndroidColor(0x182238, 0xF0F4FF); }
static inline UIColor *PLClientMuted(void) { return PLAndroidColor(0x5D6C82, 0xB1BDD1); }
static inline UIColor *PLClientAccent(void) { return PLAndroidColor(0x315FDF, 0x94B7FF); }
static inline UIColor *PLClientOnAccent(void) { return PLAndroidColor(0xFFFFFF, 0x0E1420); }
static inline UIColor *PLClientOnline(void) { return PLAndroidColor(0x087F60, 0x63DFB6); }
static inline UIColor *PLClientPrimaryFill(void) { return PLAndroidColor(0x3261E7, 0x3261E7); }
static inline UIColor *PLClientPrimaryInk(void) { return PLAndroidColor(0xFFFFFF, 0xFFFFFF); }
static inline UIColor *PLClientBorder(void) { return PLAndroidColor(0xE5EAF1, 0x2C374B); }
static inline UIColor *PLClientTint(void) { return PLAndroidColor(0xEDF3FF, 0x20365A); }
static inline UIColor *PLClientMint(void) { return PLAndroidColor(0xE2F6ED, 0x13392F); }
static inline UIColor *PLClientGlass(void) { return PLClientAlphaColor(0xEBFFFFFF, 0xF0181F2E); }
static inline UIColor *PLClientGlassBorder(void) { return PLClientAlphaColor(0xD9D8E2F0, 0x38FFFFFF); }

static NSString * const PLMatteSolidPreference = @"PiuLink.MatteSolid";
static NSString * const PLMatteReducedMotionPreference = @"PiuLink.MatteReducedMotion";
static NSString * const PLMatteThemePreference = @"PiuLink.MatteTheme";

static inline UIUserInterfaceStyle PLPreferredInterfaceStyle(void) {
    NSString *theme = [NSUserDefaults.standardUserDefaults stringForKey:PLMatteThemePreference];
    if ([theme isEqualToString:@"dark"]) return UIUserInterfaceStyleDark;
    if ([theme isEqualToString:@"system"]) return UIUserInterfaceStyleUnspecified;
    return UIUserInterfaceStyleLight;
}

static inline BOOL PLMatteSolid(void) {
    return UIAccessibilityIsReduceTransparencyEnabled() ||
        [NSUserDefaults.standardUserDefaults boolForKey:PLMatteSolidPreference];
}

static inline BOOL PLMatteReducedMotion(void) {
    return UIAccessibilityIsReduceMotionEnabled() ||
        [NSUserDefaults.standardUserDefaults boolForKey:PLMatteReducedMotionPreference];
}

static inline void PLBentoSurface(UIView *view, UIColor *fill) {
    view.backgroundColor = fill;
    view.layer.cornerRadius = 16;
    view.layer.cornerCurve = kCACornerCurveContinuous;
    view.layer.borderWidth = 1;
    view.layer.borderColor = [PLClientBorder() resolvedColorWithTraitCollection:view.traitCollection].CGColor;
    view.clipsToBounds = YES;
}

static inline void PLAnimateBentoEntrance(UIView *view, NSTimeInterval duration, CGFloat offset) {
    if (PLMatteReducedMotion() || !view.window) return;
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
    configuration.baseBackgroundColor = primary ? PLClientPrimaryFill() : PLClientControl();
    configuration.baseForegroundColor = primary ? PLClientPrimaryInk() : PLClientInk();
    configuration.cornerStyle = UIButtonConfigurationCornerStyleFixed;
    configuration.background.cornerRadius = 10;
    configuration.background.strokeColor = primary ? PLClientAlphaColor(0x21224BC5, 0x3394B7FF) : PLClientBorder();
    configuration.background.strokeWidth = 1;
    configuration.contentInsets = NSDirectionalEdgeInsetsMake(10, 16, 10, 16);
    UIButton *button = [UIButton buttonWithConfiguration:configuration primaryAction:nil];
    [button.heightAnchor constraintGreaterThanOrEqualToConstant:44].active = YES;
    return button;
}
