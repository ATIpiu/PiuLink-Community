#import "PLAndroidTheme.h"

static inline UIColor *PLHomeAlphaColor(uint32_t light, uint32_t dark) {
    return [UIColor colorWithDynamicProvider:^UIColor *(UITraitCollection *traits) {
        uint32_t argb = traits.userInterfaceStyle == UIUserInterfaceStyleDark ? dark : light;
        return [UIColor colorWithRed:((argb >> 16) & 255) / 255.0
                               green:((argb >> 8) & 255) / 255.0
                                blue:(argb & 255) / 255.0 alpha:(argb >> 24) / 255.0];
    }];
}

static inline UIColor *PLHomeRim(void) { return PLHomeAlphaColor(0x20141517, 0xFF34363C); }
static inline UIColor *PLHomeSubtleRim(void) { return PLHomeAlphaColor(0x15141517, 0xFF2A2C32); }

static inline UILabel *PLHomeLabel(NSString *text, CGFloat size, UIFontWeight weight, UIFontTextStyle style) {
    UILabel *label = [UILabel new];
    label.text = text;
    label.textColor = PLClientInk();
    label.font = [[UIFontMetrics metricsForTextStyle:style]
        scaledFontForFont:[UIFont systemFontOfSize:size weight:weight]];
    label.adjustsFontForContentSizeCategory = YES;
    return label;
}

static inline UIButton *PLHomeButton(NSString *title, NSString *symbol, BOOL primary, BOOL iconOnly) {
    UIButtonConfiguration *config = UIButtonConfiguration.filledButtonConfiguration;
    config.title = title;
    config.image = symbol.length ? [UIImage systemImageNamed:symbol] : nil;
    config.preferredSymbolConfigurationForImage =
        [UIImageSymbolConfiguration configurationWithPointSize:iconOnly ? 20 : 15 weight:UIImageSymbolWeightMedium];
    config.imagePadding = primary ? 9 : 7;
    config.cornerStyle = UIButtonConfigurationCornerStyleCapsule;
    config.baseBackgroundColor = primary ? PLClientAccent() : PLClientControl();
    config.baseForegroundColor = primary ? PLClientOnAccent() : PLClientInk();
    config.contentInsets = iconOnly ? NSDirectionalEdgeInsetsMake(0, 0, 0, 0) :
        NSDirectionalEdgeInsetsMake(8, primary ? 22 : 15, 8, primary ? 22 : 15);
    if (!primary) {
        UIBackgroundConfiguration *background = config.background;
        background.strokeColor = PLHomeRim();
        background.strokeWidth = 1;
        config.background = background;
    }
    if (!iconOnly) {
        config.titleTextAttributesTransformer = ^NSDictionary *(NSDictionary *attributes) {
            NSMutableDictionary *text = attributes.mutableCopy;
            UIFont *font = [UIFont systemFontOfSize:primary ? 15 : 13.5 weight:UIFontWeightMedium];
            text[NSFontAttributeName] = [[UIFontMetrics metricsForTextStyle:UIFontTextStyleSubheadline] scaledFontForFont:font];
            return text;
        };
    }
    UIButton *button = [UIButton buttonWithConfiguration:config primaryAction:nil];
    [button.heightAnchor constraintGreaterThanOrEqualToConstant:iconOnly ? 44 : (primary ? 50 : 48)].active = YES;
    button.titleLabel.numberOfLines = 0;
    return button;
}

@interface PLHomeCoverImageView : UIImageView
@end

@interface PLHomeCard : UIStackView
@property (nonatomic) BOOL available;
@property (nonatomic) BOOL emphasized;
- (void)configureSurface;
@end

@interface PLHomeTab : UIControl
- (instancetype)initWithTitle:(NSString *)title symbol:(NSString *)symbol;
- (void)useAccessibilityLayout:(BOOL)accessibility;
@end

#if defined(PL_ANDROID_HOME_IMPLEMENTATION)
@implementation PLHomeCoverImageView
- (CGSize)intrinsicContentSize {
    return CGSizeMake(UIViewNoIntrinsicMetric, UIViewNoIntrinsicMetric);
}
@end

@implementation PLHomeCard
- (void)configureSurface {
    self.layer.cornerRadius = 24;
    self.layer.borderWidth = 1;
    self.clipsToBounds = YES;
    [self updateHomeSurface];
}

- (void)updateHomeSurface {
    CAGradientLayer *gradient = (CAGradientLayer *)self.layer;
    UIColor *start = self.available ? PLAndroidColor(0xFFFFFF, 0x23252A) : PLClientSurface();
    UIColor *end = self.available ? PLAndroidColor(0xF7F8FA, 0x1A1C20) : PLAndroidColor(0xF6F7F9, 0x1A1C20);
    UIColor *rim = self.emphasized ? PLClientAccent() : (self.available ? PLHomeRim() : PLHomeSubtleRim());
    UITraitCollection *traits = self.traitCollection;
    gradient.startPoint = CGPointMake(0, 0);
    gradient.endPoint = CGPointMake(1, 1);
    gradient.colors = @[
        (__bridge id)[start resolvedColorWithTraitCollection:traits].CGColor,
        (__bridge id)[end resolvedColorWithTraitCollection:traits].CGColor,
    ];
    gradient.borderColor = [rim resolvedColorWithTraitCollection:traits].CGColor;
    gradient.borderWidth = self.emphasized ? 1.5 : 1;
}
+ (Class)layerClass { return CAGradientLayer.class; }
- (void)setEmphasized:(BOOL)emphasized {
    _emphasized = emphasized;
    [self updateHomeSurface];
}
- (void)traitCollectionDidChange:(UITraitCollection *)previous {
    [super traitCollectionDidChange:previous];
    if ([self.traitCollection hasDifferentColorAppearanceComparedToTraitCollection:previous]) [self updateHomeSurface];
}
@end

@implementation PLHomeTab {
    UIStackView *_content;
    UIImageView *_icon;
    UIView *_selection;
    UILabel *_label;
}
- (instancetype)initWithTitle:(NSString *)title symbol:(NSString *)symbol {
    self = [super initWithFrame:CGRectZero];
    if (!self) return nil;
    self.isAccessibilityElement = YES;
    self.accessibilityLabel = title;

    _icon = [[UIImageView alloc] initWithImage:[UIImage systemImageNamed:symbol withConfiguration:
        [UIImageSymbolConfiguration configurationWithPointSize:22 weight:UIImageSymbolWeightRegular]]];
    _icon.translatesAutoresizingMaskIntoConstraints = NO;
    _selection = [UIView new];
    _selection.layer.cornerRadius = 16;
    [_selection addSubview:_icon];

    _label = PLHomeLabel(title, 12, UIFontWeightRegular, UIFontTextStyleCaption1);
    _label.textAlignment = NSTextAlignmentCenter;
    _label.numberOfLines = 0;
    [_label setContentCompressionResistancePriority:UILayoutPriorityDefaultLow forAxis:UILayoutConstraintAxisHorizontal];

    _content = [[UIStackView alloc] initWithArrangedSubviews:@[_selection, _label]];
    _content.alignment = UIStackViewAlignmentCenter;
    _content.userInteractionEnabled = NO;
    _content.translatesAutoresizingMaskIntoConstraints = NO;
    [self addSubview:_content];
    [NSLayoutConstraint activateConstraints:@[
        [_content.centerXAnchor constraintEqualToAnchor:self.centerXAnchor],
        [_content.centerYAnchor constraintEqualToAnchor:self.centerYAnchor],
        [_content.leadingAnchor constraintGreaterThanOrEqualToAnchor:self.leadingAnchor constant:4],
        [_content.trailingAnchor constraintLessThanOrEqualToAnchor:self.trailingAnchor constant:-4],
        [_selection.widthAnchor constraintEqualToConstant:56],
        [_selection.heightAnchor constraintEqualToConstant:32],
        [_icon.centerXAnchor constraintEqualToAnchor:_selection.centerXAnchor],
        [_icon.centerYAnchor constraintEqualToAnchor:_selection.centerYAnchor],
    ]];
    [self setSelected:NO];
    [self useAccessibilityLayout:NO];
    return self;
}
- (void)setSelected:(BOOL)selected {
    [super setSelected:selected];
    self.accessibilityTraits = UIAccessibilityTraitButton | (selected ? UIAccessibilityTraitSelected : 0);
    UIColor *ink = selected ? PLClientAccent() : PLClientMuted();
    _label.textColor = ink;
    _icon.tintColor = ink;
    _selection.backgroundColor = selected ? PLAndroidColor(0xE2E4E9, 0x2A2C32) : UIColor.clearColor;
}
- (void)useAccessibilityLayout:(BOOL)accessibility {
    _content.axis = accessibility ? UILayoutConstraintAxisHorizontal : UILayoutConstraintAxisVertical;
    _content.spacing = accessibility ? 6 : 0;
    UIFont *base = [UIFont systemFontOfSize:accessibility ? 17 : 12 weight:UIFontWeightRegular];
    UIFontMetrics *metrics = [UIFontMetrics metricsForTextStyle:accessibility ? UIFontTextStyleBody : UIFontTextStyleCaption1];
    _label.font = [metrics scaledFontForFont:base maximumPointSize:accessibility ? 26 : 17];
}
- (void)setHighlighted:(BOOL)highlighted {
    [super setHighlighted:highlighted];
    if (UIAccessibilityIsReduceMotionEnabled()) return;
    [UIView animateWithDuration:0.21 delay:0 usingSpringWithDamping:0.83 initialSpringVelocity:0.3
                        options:UIViewAnimationOptionBeginFromCurrentState | UIViewAnimationOptionAllowUserInteraction animations:^{
        self->_content.transform = highlighted ? CGAffineTransformMakeScale(0.96, 0.96) : CGAffineTransformIdentity;
    } completion:nil];
}
@end
#endif
