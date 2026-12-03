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

static inline UIColor *PLClientCanvas(void) { return PLAndroidColor(0xEDEFEA, 0x101112); }
static inline UIColor *PLClientSurface(void) { return PLAndroidColor(0xFFFFFF, 0x18191A); }
static inline UIColor *PLClientInk(void) { return PLAndroidColor(0x182320, 0xF4F1EC); }
static inline UIColor *PLClientMuted(void) { return PLAndroidColor(0x52635B, 0xB8B7B3); }
static inline UIColor *PLClientAccent(void) { return PLAndroidColor(0x235E4A, 0xEBE8E2); }
static inline UIColor *PLClientOnAccent(void) { return PLAndroidColor(0xFFFFFF, 0x18191A); }

static inline UIButton *PLClientButton(NSString *title, NSString *symbol, BOOL primary) {
    UIButtonConfiguration *configuration = primary ? UIButtonConfiguration.filledButtonConfiguration :
        UIButtonConfiguration.tintedButtonConfiguration;
    configuration.title = title;
    configuration.image = [UIImage systemImageNamed:symbol];
    configuration.imagePadding = 8;
    configuration.baseBackgroundColor = PLClientAccent();
    configuration.baseForegroundColor = primary ? PLClientOnAccent() : PLClientInk();
    configuration.cornerStyle = UIButtonConfigurationCornerStyleMedium;
    configuration.contentInsets = NSDirectionalEdgeInsetsMake(10, 14, 10, 14);
    UIButton *button = [UIButton buttonWithConfiguration:configuration primaryAction:nil];
    [button.heightAnchor constraintGreaterThanOrEqualToConstant:44].active = YES;
    return button;
}
