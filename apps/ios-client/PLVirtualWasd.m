#import "PLVirtualWasd.h"
#import "PLAndroidTheme.h"

static NSString *const kPLWasdVisibleKey = @"piulink.virtualWasd.visible";
static NSString *const kPLWasdCenterXKey = @"piulink.virtualWasd.centerX";
static NSString *const kPLWasdCenterYKey = @"piulink.virtualWasd.centerY";
static NSString *const kPLWasdLandscapeCenterXKey = @"piulink.virtualWasd.landscape.centerX";
static NSString *const kPLWasdLandscapeCenterYKey = @"piulink.virtualWasd.landscape.centerY";
static NSString *const kPLWasdPortraitCenterXKey = @"piulink.virtualWasd.portrait.centerX";
static NSString *const kPLWasdPortraitCenterYKey = @"piulink.virtualWasd.portrait.centerY";
static NSString *const kPLWasdScaleKey   = @"piulink.virtualWasd.scale";
static NSString *const kPLWasdOpacityKey = @"piulink.virtualWasd.opacity";

static const CGFloat kPLWasdDefaultCenterX = 0.16;
static const CGFloat kPLWasdDefaultCenterY = 0.72;
static const CGFloat kPLWasdDefaultScale   = 1.0;
static const CGFloat kPLWasdDefaultOpacity = 0.78;
static const CGFloat kPLWasdMinScale       = 0.7;
static const CGFloat kPLWasdMaxScale       = 1.6;
static const CGFloat kPLWasdMinOpacity     = 0.25;
static const CGFloat kPLWasdMaxOpacity     = 1.0;
static const CGFloat kPLWasdBaseSize       = 156.0;
static const CGFloat kPLWasdKnobSize       = 60.0;
static const CGFloat kPLWasdDeadzoneRatio  = 0.22;

static const short kPLVK_W = 0x57;
static const short kPLVK_A = 0x41;
static const short kPLVK_S = 0x53;
static const short kPLVK_D = 0x44;

static BOOL PLWasdIsChinese(void) {
    NSString *lang = NSLocale.preferredLanguages.firstObject ?: @"";
    return [lang hasPrefix:@"zh"];
}

static NSString *PLWasdText(NSString *en, NSString *zh) {
    return PLWasdIsChinese() ? zh : en;
}

static CGFloat PLWasdClamp(CGFloat val, CGFloat lo, CGFloat hi) {
    if (val < lo) return lo;
    if (val > hi) return hi;
    return val;
}

@implementation PLVirtualWasdConfig

+ (instancetype)defaultConfig {
    PLVirtualWasdConfig *cfg = [PLVirtualWasdConfig new];
    cfg.visible = NO;
    cfg.centerX = kPLWasdDefaultCenterX;
    cfg.centerY = kPLWasdDefaultCenterY;
    cfg.scale = kPLWasdDefaultScale;
    cfg.opacity = kPLWasdDefaultOpacity;
    return cfg;
}

+ (NSString *)centerXKeyForLandscape:(BOOL)landscape {
    return landscape ? kPLWasdLandscapeCenterXKey : kPLWasdPortraitCenterXKey;
}

+ (NSString *)centerYKeyForLandscape:(BOOL)landscape {
    return landscape ? kPLWasdLandscapeCenterYKey : kPLWasdPortraitCenterYKey;
}

+ (instancetype)loadConfig {
    return [self loadConfigForLandscape:YES];
}

+ (instancetype)loadConfigForLandscape:(BOOL)landscape {
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    PLVirtualWasdConfig *cfg = [self defaultConfig];
    if ([defaults objectForKey:kPLWasdVisibleKey] != nil) {
        cfg.visible = [defaults boolForKey:kPLWasdVisibleKey];
    }
    NSString *cxKey = [self centerXKeyForLandscape:landscape];
    NSString *cyKey = [self centerYKeyForLandscape:landscape];
    if ([defaults objectForKey:cxKey] != nil) {
        cfg.centerX = PLWasdClamp([defaults doubleForKey:cxKey], 0.05, 0.95);
    } else if ([defaults objectForKey:kPLWasdCenterXKey] != nil) {
        cfg.centerX = PLWasdClamp([defaults doubleForKey:kPLWasdCenterXKey], 0.05, 0.95);
    }
    if ([defaults objectForKey:cyKey] != nil) {
        cfg.centerY = PLWasdClamp([defaults doubleForKey:cyKey], 0.08, 0.92);
    } else if ([defaults objectForKey:kPLWasdCenterYKey] != nil) {
        cfg.centerY = PLWasdClamp([defaults doubleForKey:kPLWasdCenterYKey], 0.08, 0.92);
    }
    if ([defaults objectForKey:kPLWasdScaleKey] != nil) {
        cfg.scale = PLWasdClamp([defaults doubleForKey:kPLWasdScaleKey], kPLWasdMinScale, kPLWasdMaxScale);
    }
    if ([defaults objectForKey:kPLWasdOpacityKey] != nil) {
        cfg.opacity = PLWasdClamp([defaults doubleForKey:kPLWasdOpacityKey], kPLWasdMinOpacity, kPLWasdMaxOpacity);
    }
    return cfg;
}

- (void)save {
    BOOL landscape = YES;
    UIScreen *screen = UIScreen.mainScreen;
    if (screen) {
        landscape = screen.bounds.size.width >= screen.bounds.size.height;
    }
    [self saveForLandscape:landscape];
}

- (void)saveForLandscape:(BOOL)landscape {
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    [defaults setBool:self.visible forKey:kPLWasdVisibleKey];
    [defaults setDouble:PLWasdClamp(self.centerX, 0.05, 0.95) forKey:[PLVirtualWasdConfig centerXKeyForLandscape:landscape]];
    [defaults setDouble:PLWasdClamp(self.centerY, 0.08, 0.92) forKey:[PLVirtualWasdConfig centerYKeyForLandscape:landscape]];
    [defaults setDouble:PLWasdClamp(self.scale, kPLWasdMinScale, kPLWasdMaxScale) forKey:kPLWasdScaleKey];
    [defaults setDouble:PLWasdClamp(self.opacity, kPLWasdMinOpacity, kPLWasdMaxOpacity) forKey:kPLWasdOpacityKey];
}

- (void)resetToDefaults {
    self.centerX = kPLWasdDefaultCenterX;
    self.centerY = kPLWasdDefaultCenterY;
    self.scale = kPLWasdDefaultScale;
    self.opacity = kPLWasdDefaultOpacity;
}

@end

@interface PLVirtualWasdView ()
@property (nonatomic, strong, readwrite) PLVirtualWasdConfig *config;
@property (nonatomic, assign) BOOL currentLandscape;
@property (nonatomic, strong) UIView *padContainer;
@property (nonatomic, strong) UIView *outerRing;
@property (nonatomic, strong) UIView *innerKnob;
@property (nonatomic, strong) CAShapeLayer *editBorderLayer;
@property (nonatomic, strong) NSDictionary<NSNumber *, UILabel *> *dirLabels;
@property (nonatomic, strong) UIVisualEffectView *editToolbar;
@property (nonatomic, strong) UIView *editDivider;
@property (nonatomic, strong) UIButton *resetButton;
@property (nonatomic, strong) UISlider *scaleSlider;
@property (nonatomic, strong) UISlider *opacitySlider;
@property (nonatomic, strong) UILabel *scaleValueLabel;
@property (nonatomic, strong) UILabel *opacityValueLabel;
@property (nonatomic, strong) NSLayoutConstraint *editToolbarTopConstraint;
@property (nonatomic, strong, nullable) UITouch *activeTouch;
@property (nonatomic, assign) CGPoint dragStartTouch;
@property (nonatomic, assign) CGPoint dragStartCenter;
@property (nonatomic, assign) BOOL keyW;
@property (nonatomic, assign) BOOL keyA;
@property (nonatomic, assign) BOOL keyS;
@property (nonatomic, assign) BOOL keyD;
@end

@implementation PLVirtualWasdView

- (instancetype)initWithFrame:(CGRect)frame {
    if (self = [super initWithFrame:frame]) {
        self.backgroundColor = UIColor.clearColor;
        self.multipleTouchEnabled = YES;
        self.exclusiveTouch = NO;
        _currentLandscape = frame.size.width >= frame.size.height;
        _config = [PLVirtualWasdConfig loadConfigForLandscape:_currentLandscape];
        [self buildPadViews];
        [self buildEditToolbar];
        [self applyConfig];
    }
    return self;
}

- (void)buildPadViews {
    _padContainer = [[UIView alloc] initWithFrame:CGRectMake(0, 0, kPLWasdBaseSize, kPLWasdBaseSize)];
    _padContainer.backgroundColor = UIColor.clearColor;
    _padContainer.userInteractionEnabled = NO;
    [self addSubview:_padContainer];

    _outerRing = [[UIView alloc] initWithFrame:_padContainer.bounds];
    _outerRing.backgroundColor = [UIColor colorWithRed:0.055 green:0.078 blue:0.125 alpha:0.46];
    _outerRing.layer.cornerRadius = kPLWasdBaseSize * 0.5;
    _outerRing.layer.borderWidth = 1.5;
    _outerRing.layer.borderColor = [UIColor colorWithWhite:1.0 alpha:0.45].CGColor;
    _outerRing.layer.shadowColor = [UIColor colorWithRed:0.05 green:0.10 blue:0.27 alpha:1.0].CGColor;
    _outerRing.layer.shadowOpacity = 0.28;
    _outerRing.layer.shadowRadius = 10.0;
    _outerRing.layer.shadowOffset = CGSizeMake(0, 3);
    [_padContainer addSubview:_outerRing];

    // Subtle inner guide ring (Honor of Kings style concentric ring)
    CGFloat innerGuideSize = kPLWasdBaseSize * 0.52;
    UIView *innerGuide = [[UIView alloc] initWithFrame:CGRectMake(
        (kPLWasdBaseSize - innerGuideSize) * 0.5,
        (kPLWasdBaseSize - innerGuideSize) * 0.5,
        innerGuideSize,
        innerGuideSize)];
    innerGuide.backgroundColor = UIColor.clearColor;
    innerGuide.layer.cornerRadius = innerGuideSize * 0.5;
    innerGuide.layer.borderWidth = 1.0;
    innerGuide.layer.borderColor = [UIColor colorWithWhite:1.0 alpha:0.20].CGColor;
    [_outerRing addSubview:innerGuide];

    // Directional labels W / A / S / D
    NSMutableDictionary *labels = [NSMutableDictionary dictionary];
    NSArray *specs = @[
        @{@"key": @(kPLVK_W), @"text": @"W", @"cx": @(0.50), @"cy": @(0.13)},
        @{@"key": @(kPLVK_S), @"text": @"S", @"cx": @(0.50), @"cy": @(0.87)},
        @{@"key": @(kPLVK_A), @"text": @"A", @"cx": @(0.13), @"cy": @(0.50)},
        @{@"key": @(kPLVK_D), @"text": @"D", @"cx": @(0.87), @"cy": @(0.50)},
    ];
    for (NSDictionary *spec in specs) {
        UILabel *lbl = [[UILabel alloc] initWithFrame:CGRectMake(0, 0, 24, 20)];
        lbl.text = spec[@"text"];
        lbl.font = [UIFont systemFontOfSize:13 weight:UIFontWeightSemibold];
        lbl.textAlignment = NSTextAlignmentCenter;
        lbl.textColor = [UIColor colorWithRed:0.94 green:0.96 blue:1.0 alpha:0.72];
        lbl.center = CGPointMake(kPLWasdBaseSize * [spec[@"cx"] doubleValue],
                                 kPLWasdBaseSize * [spec[@"cy"] doubleValue]);
        [_outerRing addSubview:lbl];
        labels[spec[@"key"]] = lbl;
    }
    _dirLabels = [labels copy];

    // Thumbstick knob
    _innerKnob = [[UIView alloc] initWithFrame:CGRectMake(0, 0, kPLWasdKnobSize, kPLWasdKnobSize)];
    _innerKnob.center = CGPointMake(kPLWasdBaseSize * 0.5, kPLWasdBaseSize * 0.5);
    _innerKnob.backgroundColor = [UIColor colorWithRed:0.94 green:0.96 blue:1.0 alpha:0.42];
    _innerKnob.layer.cornerRadius = kPLWasdKnobSize * 0.5;
    _innerKnob.layer.borderWidth = 1.8;
    _innerKnob.layer.borderColor = [UIColor colorWithWhite:1.0 alpha:0.88].CGColor;
    _innerKnob.layer.shadowColor = [UIColor colorWithRed:0.05 green:0.10 blue:0.27 alpha:1.0].CGColor;
    _innerKnob.layer.shadowOpacity = 0.30;
    _innerKnob.layer.shadowRadius = 7.0;
    _innerKnob.layer.shadowOffset = CGSizeMake(0, 2);
    [_padContainer addSubview:_innerKnob];

    // Dashed edit border shown in edit mode
    _editBorderLayer = [CAShapeLayer layer];
    _editBorderLayer.fillColor = UIColor.clearColor.CGColor;
    _editBorderLayer.strokeColor = [UIColor colorWithRed:0.58 green:0.72 blue:1.0 alpha:0.95].CGColor;
    _editBorderLayer.lineWidth = 2.0;
    _editBorderLayer.lineDashPattern = @[@6, @4];
    _editBorderLayer.path = [UIBezierPath bezierPathWithOvalInRect:CGRectInset(_padContainer.bounds, -4, -4)].CGPath;
    _editBorderLayer.hidden = YES;
    [_padContainer.layer addSublayer:_editBorderLayer];
}

- (void)buildEditToolbar {
    BOOL solid = PLMatteSolid();
    _editToolbar = [[UIVisualEffectView alloc] initWithEffect:solid ? nil :
        [UIBlurEffect effectWithStyle:UIBlurEffectStyleSystemChromeMaterial]];
    _editToolbar.translatesAutoresizingMaskIntoConstraints = NO;
    _editToolbar.layer.cornerRadius = 16;
    _editToolbar.layer.cornerCurve = kCACornerCurveContinuous;
    _editToolbar.layer.borderWidth = 1;
    _editToolbar.clipsToBounds = YES;
    _editToolbar.contentView.backgroundColor = solid ? PLClientSurface() : PLClientGlass();
    _editToolbar.hidden = YES;
    [self addSubview:_editToolbar];

    UILabel *title = [UILabel new];
    title.text = PLWasdText(@"Drag WASD to reposition", @"拖动方向盘调整位置");
    title.font = [UIFont systemFontOfSize:12.5 weight:UIFontWeightSemibold];
    title.textColor = PLClientInk();
    [title setContentCompressionResistancePriority:UILayoutPriorityDefaultLow forAxis:UILayoutConstraintAxisHorizontal];

    UIButton *resetBtn = [UIButton buttonWithType:UIButtonTypeSystem];
    [resetBtn setTitle:PLWasdText(@"Reset", @"重置") forState:UIControlStateNormal];
    resetBtn.titleLabel.font = [UIFont systemFontOfSize:12.5 weight:UIFontWeightMedium];
    [resetBtn setTitleColor:PLClientInk() forState:UIControlStateNormal];
    resetBtn.backgroundColor = PLClientControl();
    resetBtn.layer.cornerRadius = 8;
    resetBtn.layer.cornerCurve = kCACornerCurveContinuous;
    resetBtn.layer.borderWidth = 1;
    resetBtn.contentEdgeInsets = UIEdgeInsetsMake(4, 10, 4, 10);
    [resetBtn.heightAnchor constraintEqualToConstant:28].active = YES;
    [resetBtn addTarget:self action:@selector(resetTapped) forControlEvents:UIControlEventTouchUpInside];
    _resetButton = resetBtn;

    UIButton *doneBtn = [UIButton buttonWithType:UIButtonTypeSystem];
    [doneBtn setTitle:PLWasdText(@"Done", @"完成") forState:UIControlStateNormal];
    doneBtn.titleLabel.font = [UIFont systemFontOfSize:12.5 weight:UIFontWeightSemibold];
    [doneBtn setTitleColor:PLClientPrimaryInk() forState:UIControlStateNormal];
    doneBtn.backgroundColor = PLClientPrimaryFill();
    doneBtn.layer.cornerRadius = 8;
    doneBtn.layer.cornerCurve = kCACornerCurveContinuous;
    doneBtn.contentEdgeInsets = UIEdgeInsetsMake(4, 12, 4, 12);
    [doneBtn.heightAnchor constraintEqualToConstant:28].active = YES;
    [doneBtn addTarget:self action:@selector(doneTapped) forControlEvents:UIControlEventTouchUpInside];

    UIView *headerSpacer = [UIView new];
    [headerSpacer setContentHuggingPriority:UILayoutPriorityDefaultLow forAxis:UILayoutConstraintAxisHorizontal];
    UIStackView *topRow = [[UIStackView alloc] initWithArrangedSubviews:@[title, headerSpacer, resetBtn, doneBtn]];
    topRow.axis = UILayoutConstraintAxisHorizontal;
    topRow.alignment = UIStackViewAlignmentCenter;
    topRow.spacing = 6;

    _editDivider = [UIView new];
    _editDivider.translatesAutoresizingMaskIntoConstraints = NO;
    _editDivider.backgroundColor = PLClientBorder();
    [_editDivider.heightAnchor constraintEqualToConstant:1.0 / MAX(UIScreen.mainScreen.scale, 1.0)].active = YES;

    UILabel *sizeTitle = [UILabel new];
    sizeTitle.text = PLWasdText(@"Size", @"大小");
    sizeTitle.font = [UIFont systemFontOfSize:11.5 weight:UIFontWeightMedium];
    sizeTitle.textColor = PLClientInk();
    [sizeTitle setContentHuggingPriority:UILayoutPriorityRequired forAxis:UILayoutConstraintAxisHorizontal];

    _scaleSlider = [UISlider new];
    _scaleSlider.minimumValue = (float)kPLWasdMinScale;
    _scaleSlider.maximumValue = (float)kPLWasdMaxScale;
    _scaleSlider.minimumTrackTintColor = PLClientPrimaryFill();
    _scaleSlider.maximumTrackTintColor = PLClientBorder();
    [_scaleSlider addTarget:self action:@selector(scaleSliderChanged:) forControlEvents:UIControlEventValueChanged];

    _scaleValueLabel = [UILabel new];
    _scaleValueLabel.font = [UIFont monospacedDigitSystemFontOfSize:11.5 weight:UIFontWeightSemibold];
    _scaleValueLabel.textColor = PLClientAccent();
    _scaleValueLabel.textAlignment = NSTextAlignmentRight;
    [_scaleValueLabel.widthAnchor constraintEqualToConstant:36].active = YES;

    UILabel *opTitle = [UILabel new];
    opTitle.text = PLWasdText(@"Alpha", @"透明");
    opTitle.font = [UIFont systemFontOfSize:11.5 weight:UIFontWeightMedium];
    opTitle.textColor = PLClientInk();
    [opTitle setContentHuggingPriority:UILayoutPriorityRequired forAxis:UILayoutConstraintAxisHorizontal];

    _opacitySlider = [UISlider new];
    _opacitySlider.minimumValue = (float)kPLWasdMinOpacity;
    _opacitySlider.maximumValue = (float)kPLWasdMaxOpacity;
    _opacitySlider.minimumTrackTintColor = PLClientPrimaryFill();
    _opacitySlider.maximumTrackTintColor = PLClientBorder();
    [_opacitySlider addTarget:self action:@selector(opacitySliderChanged:) forControlEvents:UIControlEventValueChanged];

    _opacityValueLabel = [UILabel new];
    _opacityValueLabel.font = [UIFont monospacedDigitSystemFontOfSize:11.5 weight:UIFontWeightSemibold];
    _opacityValueLabel.textColor = PLClientAccent();
    _opacityValueLabel.textAlignment = NSTextAlignmentRight;
    [_opacityValueLabel.widthAnchor constraintEqualToConstant:36].active = YES;

    UIStackView *sliderRow = [[UIStackView alloc] initWithArrangedSubviews:@[
        sizeTitle, _scaleSlider, _scaleValueLabel, opTitle, _opacitySlider, _opacityValueLabel
    ]];
    sliderRow.axis = UILayoutConstraintAxisHorizontal;
    sliderRow.spacing = 6;
    sliderRow.alignment = UIStackViewAlignmentCenter;
    [_scaleSlider.widthAnchor constraintEqualToAnchor:_opacitySlider.widthAnchor].active = YES;

    UIStackView *stack = [[UIStackView alloc] initWithArrangedSubviews:@[topRow, _editDivider, sliderRow]];
    stack.translatesAutoresizingMaskIntoConstraints = NO;
    stack.axis = UILayoutConstraintAxisVertical;
    stack.spacing = 6;
    [_editToolbar.contentView addSubview:stack];

    UILayoutGuide *safe = self.safeAreaLayoutGuide;
    NSLayoutConstraint *preferredWidth = [_editToolbar.widthAnchor constraintEqualToConstant:410];
    preferredWidth.priority = UILayoutPriorityDefaultHigh;
    _editToolbarTopConstraint = [_editToolbar.topAnchor constraintEqualToAnchor:safe.topAnchor constant:8];
    [NSLayoutConstraint activateConstraints:@[
        preferredWidth,
        _editToolbarTopConstraint,
        [_editToolbar.centerXAnchor constraintEqualToAnchor:safe.centerXAnchor],
        [_editToolbar.leadingAnchor constraintGreaterThanOrEqualToAnchor:safe.leadingAnchor constant:12],
        [_editToolbar.trailingAnchor constraintLessThanOrEqualToAnchor:safe.trailingAnchor constant:-12],
        [stack.topAnchor constraintEqualToAnchor:_editToolbar.contentView.topAnchor constant:8],
        [stack.bottomAnchor constraintEqualToAnchor:_editToolbar.contentView.bottomAnchor constant:-8],
        [stack.leadingAnchor constraintEqualToAnchor:_editToolbar.contentView.leadingAnchor constant:12],
        [stack.trailingAnchor constraintEqualToAnchor:_editToolbar.contentView.trailingAnchor constant:-12],
    ]];
    [self updateToolbarAppearance];
}

- (void)updateToolbarAppearance {
    BOOL solid = PLMatteSolid();
    UIColor *border = solid ? PLClientBorder() : PLClientGlassBorder();
    _editToolbar.layer.borderColor = [border resolvedColorWithTraitCollection:self.traitCollection].CGColor;
    _editToolbar.contentView.backgroundColor = solid ? PLClientSurface() : PLClientGlass();
    _editDivider.backgroundColor = PLClientBorder();
    _resetButton.layer.borderColor = [PLClientBorder() resolvedColorWithTraitCollection:self.traitCollection].CGColor;
}

- (void)traitCollectionDidChange:(UITraitCollection *)previousTraitCollection {
    [super traitCollectionDidChange:previousTraitCollection];
    if ([self.traitCollection hasDifferentColorAppearanceComparedToTraitCollection:previousTraitCollection]) {
        [self updateToolbarAppearance];
    }
}

- (void)applyConfig {
    BOOL shouldHide = !self.config.visible && !self.editing;
    if (shouldHide && !self.hidden) {
        [self releaseAllKeys];
    }
    self.hidden = shouldHide;
    _padContainer.transform = CGAffineTransformMakeScale(self.config.scale, self.config.scale);
    _padContainer.alpha = self.editing ? MAX(self.config.opacity, 0.55) : self.config.opacity;
    _scaleSlider.value = (float)self.config.scale;
    _opacitySlider.value = (float)self.config.opacity;
    _scaleValueLabel.text = [NSString stringWithFormat:@"%d%%", (int)llround(self.config.scale * 100.0)];
    _opacityValueLabel.text = [NSString stringWithFormat:@"%d%%", (int)llround(self.config.opacity * 100.0)];
    [self updatePadCenterFromConfig];
}

- (void)setTopReservedHeight:(CGFloat)topReservedHeight {
    if (fabs(_topReservedHeight - topReservedHeight) < 0.5) return;
    _topReservedHeight = MAX(0.0, topReservedHeight);
    [self syncEditToolbarTopOffset];
    [self updatePadCenterFromConfig];
}

- (void)setBottomReservedHeight:(CGFloat)bottomReservedHeight {
    if (fabs(_bottomReservedHeight - bottomReservedHeight) < 0.5) return;
    _bottomReservedHeight = MAX(0.0, bottomReservedHeight);
    [self updatePadCenterFromConfig];
}

- (void)setLeftObstacleRect:(CGRect)leftObstacleRect {
    if (CGRectEqualToRect(_leftObstacleRect, leftObstacleRect)) return;
    _leftObstacleRect = leftObstacleRect;
    [self updatePadCenterFromConfig];
}

- (void)syncEditToolbarTopOffset {
    if (!_editToolbarTopConstraint) return;
    CGFloat safeTop = self.safeAreaInsets.top;
    CGFloat extra = MAX(0.0, self.topReservedHeight - safeTop);
    _editToolbarTopConstraint.constant = 8.0 + extra;
}

- (void)updatePadCenterFromConfig {
    CGSize size = self.bounds.size;
    if (size.width < 1.0 || size.height < 1.0) return;
    CGFloat half = (kPLWasdBaseSize * self.config.scale) * 0.5;
    UIEdgeInsets insets = self.safeAreaInsets;
    CGFloat minX = insets.left + half + 6.0;
    CGFloat maxX = size.width - insets.right - half - 6.0;
    CGFloat minY = MAX(insets.top, self.topReservedHeight) + half + 6.0;
    CGFloat maxY = size.height - insets.bottom - MIN(self.bottomReservedHeight, size.height * 0.35) - half - 6.0;
    if (maxX < minX) maxX = minX = size.width * 0.5;
    if (maxY < minY) maxY = minY = size.height * 0.5;
    CGFloat cx = PLWasdClamp(self.config.centerX * size.width, minX, maxX);
    CGFloat cy = PLWasdClamp(self.config.centerY * size.height, minY, maxY);
    if (!self.editing && !CGRectIsEmpty(self.leftObstacleRect)) {
        CGRect padRect = CGRectMake(cx - half, cy - half, half * 2.0, half * 2.0);
        if (CGRectIntersectsRect(padRect, CGRectInset(self.leftObstacleRect, -4.0, -4.0))) {
            cx = PLWasdClamp(CGRectGetMaxX(self.leftObstacleRect) + half + 6.0, minX, maxX);
        }
    }
    _padContainer.center = CGPointMake(cx, cy);
}

- (void)layoutSubviews {
    [super layoutSubviews];
    [self syncEditToolbarTopOffset];
    CGSize sz = self.bounds.size;
    if (sz.width >= 1.0 && sz.height >= 1.0) {
        BOOL landscape = sz.width >= sz.height;
        if (landscape != _currentLandscape) {
            _currentLandscape = landscape;
            PLVirtualWasdConfig *reloaded = [PLVirtualWasdConfig loadConfigForLandscape:landscape];
            self.config.centerX = reloaded.centerX;
            self.config.centerY = reloaded.centerY;
        }
    }
    [self updatePadCenterFromConfig];
}

- (void)setEditing:(BOOL)editing {
    [self setEditing:editing animated:NO];
}

- (void)setEditing:(BOOL)editing animated:(BOOL)animated {
    if (_editing == editing) return;
    _editing = editing;
    if (editing) {
        [self releaseAllKeys];
        self.config.visible = YES;
        self.hidden = NO;
    } else {
        [self.config saveForLandscape:_currentLandscape];
        if (!self.config.visible) {
            self.hidden = YES;
        }
    }
    _editBorderLayer.hidden = !editing;
    _editToolbar.hidden = !editing;
    if (animated) {
        [UIView animateWithDuration:0.18 animations:^{
            [self applyConfig];
        }];
    } else {
        [self applyConfig];
    }
}

- (void)scaleSliderChanged:(UISlider *)slider {
    self.config.scale = PLWasdClamp(slider.value, kPLWasdMinScale, kPLWasdMaxScale);
    [self applyConfig];
}

- (void)opacitySliderChanged:(UISlider *)slider {
    self.config.opacity = PLWasdClamp(slider.value, kPLWasdMinOpacity, kPLWasdMaxOpacity);
    [self applyConfig];
}

- (void)resetTapped {
    [self.config resetToDefaults];
    [self.config saveForLandscape:_currentLandscape];
    [self applyConfig];
}

- (void)doneTapped {
    [self setEditing:NO animated:YES];
    if (self.onEditFinished) {
        self.onEditFinished();
    }
}

#pragma mark - Pass-through hit testing

- (BOOL)containsTouchPoint:(CGPoint)point {
    if (self.hidden || self.alpha <= 0.01 || !self.userInteractionEnabled) {
        return NO;
    }
    if (self.editing && !_editToolbar.hidden) {
        CGPoint toolbarPt = [self convertPoint:point toView:_editToolbar];
        if ([_editToolbar pointInside:toolbarPt withEvent:nil]) {
            return YES;
        }
    }
    CGFloat padRadius = (kPLWasdBaseSize * self.config.scale) * 0.5 + 14.0;
    CGFloat dx = point.x - _padContainer.center.x;
    CGFloat dy = point.y - _padContainer.center.y;
    return (dx * dx + dy * dy <= padRadius * padRadius);
}

- (UIView *)hitTest:(CGPoint)point withEvent:(UIEvent *)event {
    if (self.hidden || self.alpha <= 0.01 || !self.userInteractionEnabled) {
        return nil;
    }
    if (self.editing && !_editToolbar.hidden) {
        CGPoint toolbarPt = [self convertPoint:point toView:_editToolbar];
        if ([_editToolbar pointInside:toolbarPt withEvent:event]) {
            return [_editToolbar hitTest:toolbarPt withEvent:event];
        }
    }
    CGFloat padRadius = (kPLWasdBaseSize * self.config.scale) * 0.5 + 14.0;
    CGFloat dx = point.x - _padContainer.center.x;
    CGFloat dy = point.y - _padContainer.center.y;
    if (dx * dx + dy * dy <= padRadius * padRadius) {
        return self;
    }
    return nil;
}

#pragma mark - Touch handling (joystick + edit drag)

- (void)touchesBegan:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    if (self.activeTouch != nil) return;
    UITouch *touch = nil;
    for (UITouch *candidate in touches) {
        if ([self containsTouchPoint:[candidate locationInView:self]]) {
            touch = candidate;
            break;
        }
    }
    if (!touch) return;
    CGPoint pt = [touch locationInView:self];
    self.activeTouch = touch;
    if (self.editing) {
        self.dragStartTouch = pt;
        self.dragStartCenter = _padContainer.center;
    } else {
        [self updateJoystickWithPoint:pt];
    }
}

- (void)touchesMoved:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    if (!self.activeTouch || ![touches containsObject:self.activeTouch]) return;
    CGPoint pt = [self.activeTouch locationInView:self];
    if (self.editing) {
        CGSize size = self.bounds.size;
        if (size.width < 1.0 || size.height < 1.0) return;
        CGFloat half = (kPLWasdBaseSize * self.config.scale) * 0.5;
        UIEdgeInsets insets = self.safeAreaInsets;
        CGFloat minX = insets.left + half + 6.0;
        CGFloat maxX = size.width - insets.right - half - 6.0;
        CGFloat minY = MAX(insets.top, self.topReservedHeight) + half + 6.0;
        CGFloat maxY = size.height - insets.bottom - MIN(self.bottomReservedHeight, size.height * 0.35) - half - 6.0;
        if (maxX < minX) maxX = minX = size.width * 0.5;
        if (maxY < minY) maxY = minY = size.height * 0.5;
        CGFloat nx = PLWasdClamp(self.dragStartCenter.x + (pt.x - self.dragStartTouch.x), minX, maxX);
        CGFloat ny = PLWasdClamp(self.dragStartCenter.y + (pt.y - self.dragStartTouch.y), minY, maxY);
        _padContainer.center = CGPointMake(nx, ny);
        self.config.centerX = nx / size.width;
        self.config.centerY = ny / size.height;
    } else {
        [self updateJoystickWithPoint:pt];
    }
}

- (void)touchesEnded:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    if (!self.activeTouch || ![touches containsObject:self.activeTouch]) return;
    self.activeTouch = nil;
    if (self.editing) {
        [self.config saveForLandscape:_currentLandscape];
    } else {
        [self resetKnobAndReleaseKeys];
    }
}

- (void)touchesCancelled:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    if (!self.activeTouch || ![touches containsObject:self.activeTouch]) return;
    self.activeTouch = nil;
    if (self.editing) {
        [self.config saveForLandscape:_currentLandscape];
    } else {
        [self resetKnobAndReleaseKeys];
    }
}

- (void)updateJoystickWithPoint:(CGPoint)pt {
    CGFloat maxRadius = (kPLWasdBaseSize * 0.5) - (kPLWasdKnobSize * 0.42);
    CGFloat scale = MAX(self.config.scale, 0.01);
    CGFloat dx = (pt.x - _padContainer.center.x) / scale;
    CGFloat dy = (pt.y - _padContainer.center.y) / scale;
    CGFloat dist = hypot(dx, dy);

    CGFloat knobX = dx;
    CGFloat knobY = dy;
    if (dist > maxRadius && dist > 0.0) {
        knobX = (dx / dist) * maxRadius;
        knobY = (dy / dist) * maxRadius;
    }
    _innerKnob.center = CGPointMake(kPLWasdBaseSize * 0.5 + knobX, kPLWasdBaseSize * 0.5 + knobY);

    CGFloat deadzone = maxRadius * kPLWasdDeadzoneRatio;
    BOOL w = NO, a = NO, s = NO, d = NO;
    if (dist >= deadzone) {
        CGFloat angle = atan2(dy, dx); // radians, 0 = right, -pi/2 = up
        CGFloat deg = angle * (180.0 / M_PI);
        // 8-way sectors (each cardinal spans +/-67.5 deg, diagonals overlap)
        if (deg >= -157.5 && deg <= -22.5) w = YES;
        if (deg >= 22.5 && deg <= 157.5) s = YES;
        if (deg >= -67.5 && deg <= 67.5) d = YES;
        if (deg >= 112.5 || deg <= -112.5) a = YES;
    }
    [self setKeyStateW:w a:a s:s d:d];
}

- (void)resetKnobAndReleaseKeys {
    [UIView animateWithDuration:0.10 animations:^{
        self->_innerKnob.center = CGPointMake(kPLWasdBaseSize * 0.5, kPLWasdBaseSize * 0.5);
    }];
    [self setKeyStateW:NO a:NO s:NO d:NO];
}

- (void)releaseAllKeys {
    self.activeTouch = nil;
    _innerKnob.center = CGPointMake(kPLWasdBaseSize * 0.5, kPLWasdBaseSize * 0.5);
    [self setKeyStateW:NO a:NO s:NO d:NO];
}

- (void)setKeyStateW:(BOOL)w a:(BOOL)a s:(BOOL)s d:(BOOL)d {
    if (w != _keyW) {
        _keyW = w;
        [self emitKey:kPLVK_W pressed:w];
    }
    if (a != _keyA) {
        _keyA = a;
        [self emitKey:kPLVK_A pressed:a];
    }
    if (s != _keyS) {
        _keyS = s;
        [self emitKey:kPLVK_S pressed:s];
    }
    if (d != _keyD) {
        _keyD = d;
        [self emitKey:kPLVK_D pressed:d];
    }
}

- (void)emitKey:(short)vk pressed:(BOOL)pressed {
    UILabel *lbl = _dirLabels[@(vk)];
    if (lbl) {
        lbl.textColor = pressed
            ? [UIColor colorWithRed:0.580 green:0.718 blue:1.0 alpha:1.0]
            : [UIColor colorWithRed:0.94 green:0.96 blue:1.0 alpha:0.72];
    }
    BOOL anyPressed = _keyW || _keyA || _keyS || _keyD;
    _innerKnob.layer.borderColor = (anyPressed
        ? [UIColor colorWithRed:0.580 green:0.718 blue:1.0 alpha:0.96]
        : [UIColor colorWithWhite:1.0 alpha:0.88]).CGColor;
    if (self.onKeyEvent) {
        self.onKeyEvent(vk, pressed);
    }
}

@end
