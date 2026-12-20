#import "PLGamepadLayout.h"
#import <AVFoundation/AVFoundation.h>
#import <objc/runtime.h>

static NSString *const PLGamepadLayoutPortraitKey = @"PiuLink.GamepadLayout.Portrait.v1";
static NSString *const PLGamepadLayoutLandscapeKey = @"PiuLink.GamepadLayout.Landscape.v1";

static const char PLGamepadBasePosKey = 0;
static const char PLGamepadBaseBoundsKey = 0;

@implementation PLGamepadLayoutConfig

+ (instancetype)defaultConfig {
    PLGamepadLayoutConfig *cfg = [PLGamepadLayoutConfig new];
    cfg.offsetX = 0.0;
    cfg.offsetY = 0.0;
    cfg.scale = 1.0;
    cfg.opacity = 0.72;
    return cfg;
}

+ (NSString *)keyForLandscape:(BOOL)landscape {
    return landscape ? PLGamepadLayoutLandscapeKey : PLGamepadLayoutPortraitKey;
}

+ (instancetype)loadForLandscape:(BOOL)landscape {
    NSDictionary *dict = [NSUserDefaults.standardUserDefaults dictionaryForKey:[self keyForLandscape:landscape]];
    PLGamepadLayoutConfig *cfg = [self defaultConfig];
    if ([dict isKindOfClass:NSDictionary.class]) {
        if (dict[@"offsetX"]) cfg.offsetX = MAX(-0.25, MIN(0.25, [dict[@"offsetX"] doubleValue]));
        if (dict[@"offsetY"]) cfg.offsetY = MAX(-0.35, MIN(0.25, [dict[@"offsetY"] doubleValue]));
        if (dict[@"scale"])   cfg.scale   = MAX(0.65, MIN(1.45, [dict[@"scale"] doubleValue]));
        if (dict[@"opacity"]) cfg.opacity = MAX(0.20, MIN(1.0,  [dict[@"opacity"] doubleValue]));
    }
    return cfg;
}

- (void)saveForLandscape:(BOOL)landscape {
    [NSUserDefaults.standardUserDefaults setObject:@{
        @"offsetX": @(self.offsetX),
        @"offsetY": @(self.offsetY),
        @"scale": @(self.scale),
        @"opacity": @(self.opacity),
    } forKey:[PLGamepadLayoutConfig keyForLandscape:landscape]];
}

+ (void)resetForLandscape:(BOOL)landscape {
    [NSUserDefaults.standardUserDefaults removeObjectForKey:[self keyForLandscape:landscape]];
}

@end

@implementation PLGamepadLayoutOverlayView {
    UIView *_toolbar;
    UISlider *_scaleSlider;
    UISlider *_opacitySlider;
    UILabel *_hintLabel;
    PLGamepadLayoutConfig *_config;
    CGSize _lastAppliedSize;
    BOOL _lastLandscape;
    BOOL _editing;
    CGPoint _dragStartPoint;
    CGFloat _dragStartOffsetX;
    CGFloat _dragStartOffsetY;
}

- (instancetype)initWithFrame:(CGRect)frame {
    self = [super initWithFrame:frame];
    if (self) {
        self.backgroundColor = UIColor.clearColor;
        self.userInteractionEnabled = NO;
        _lastLandscape = CGRectGetWidth(frame) > CGRectGetHeight(frame);
        _config = [PLGamepadLayoutConfig loadForLandscape:_lastLandscape];
        [self buildToolbar];
    }
    return self;
}

- (void)buildToolbar {
    _toolbar = [[UIView alloc] initWithFrame:CGRectZero];
    _toolbar.backgroundColor = [UIColor colorWithRed:16/255.0 green:21/255.0 blue:33/255.0 alpha:0.94];
    _toolbar.layer.cornerRadius = 14;
    _toolbar.layer.borderWidth = 1;
    _toolbar.layer.borderColor = [UIColor colorWithWhite:1 alpha:0.18].CGColor;
    _toolbar.hidden = YES;

    _hintLabel = [UILabel new];
    _hintLabel.text = @"拖动屏幕调整虚拟手柄位置";
    _hintLabel.font = [UIFont systemFontOfSize:12 weight:UIFontWeightSemibold];
    _hintLabel.textColor = [UIColor colorWithRed:99/255.0 green:223/255.0 blue:182/255.0 alpha:1];

    UIButton *resetBtn = [self makeButton:@"重置" accent:NO action:@selector(resetCurrentOrientationLayout)];
    UIButton *doneBtn = [self makeButton:@"完成" accent:YES action:@selector(doneTapped)];

    UIStackView *topRow = [[UIStackView alloc] initWithArrangedSubviews:@[_hintLabel, resetBtn, doneBtn]];
    topRow.axis = UILayoutConstraintAxisHorizontal;
    topRow.alignment = UIStackViewAlignmentCenter;
    topRow.spacing = 8;

    UILabel *scaleLbl = [self makeLabel:@"缩放"];
    _scaleSlider = [UISlider new];
    _scaleSlider.minimumValue = 0.65;
    _scaleSlider.maximumValue = 1.45;
    _scaleSlider.value = (float)_config.scale;
    [_scaleSlider addTarget:self action:@selector(scaleChanged:) forControlEvents:UIControlEventValueChanged];

    UILabel *opLbl = [self makeLabel:@"透明"];
    _opacitySlider = [UISlider new];
    _opacitySlider.minimumValue = 0.20;
    _opacitySlider.maximumValue = 1.0;
    _opacitySlider.value = (float)_config.opacity;
    [_opacitySlider addTarget:self action:@selector(opacityChanged:) forControlEvents:UIControlEventValueChanged];

    UIStackView *sliderRow = [[UIStackView alloc] initWithArrangedSubviews:@[scaleLbl, _scaleSlider, opLbl, _opacitySlider]];
    sliderRow.axis = UILayoutConstraintAxisHorizontal;
    sliderRow.alignment = UIStackViewAlignmentCenter;
    sliderRow.spacing = 6;

    UIStackView *stack = [[UIStackView alloc] initWithArrangedSubviews:@[topRow, sliderRow]];
    stack.axis = UILayoutConstraintAxisVertical;
    stack.spacing = 8;
    stack.translatesAutoresizingMaskIntoConstraints = NO;
    [_toolbar addSubview:stack];
    [NSLayoutConstraint activateConstraints:@[
        [stack.leadingAnchor constraintEqualToAnchor:_toolbar.leadingAnchor constant:12],
        [stack.trailingAnchor constraintEqualToAnchor:_toolbar.trailingAnchor constant:-12],
        [stack.topAnchor constraintEqualToAnchor:_toolbar.topAnchor constant:8],
        [stack.bottomAnchor constraintEqualToAnchor:_toolbar.bottomAnchor constant:-8],
    ]];
    [self addSubview:_toolbar];

    UIPanGestureRecognizer *pan = [[UIPanGestureRecognizer alloc] initWithTarget:self action:@selector(handleDrag:)];
    [self addGestureRecognizer:pan];
}

- (UIButton *)makeButton:(NSString *)title accent:(BOOL)accent action:(SEL)action {
    UIButton *btn = [UIButton buttonWithType:UIButtonTypeSystem];
    [btn setTitle:title forState:UIControlStateNormal];
    [btn setTitleColor:UIColor.whiteColor forState:UIControlStateNormal];
    btn.titleLabel.font = [UIFont systemFontOfSize:12 weight:UIFontWeightSemibold];
    btn.backgroundColor = accent
        ? [UIColor colorWithRed:50/255.0 green:97/255.0 blue:231/255.0 alpha:0.95]
        : [UIColor colorWithRed:34/255.0 green:44/255.0 blue:62/255.0 alpha:0.95];
    btn.layer.cornerRadius = 8;
    btn.contentEdgeInsets = UIEdgeInsetsMake(5, 10, 5, 10);
    [btn addTarget:self action:action forControlEvents:UIControlEventTouchUpInside];
    return btn;
}

- (UILabel *)makeLabel:(NSString *)text {
    UILabel *lbl = [UILabel new];
    lbl.text = text;
    lbl.font = [UIFont systemFontOfSize:11 weight:UIFontWeightMedium];
    lbl.textColor = [UIColor colorWithWhite:0.84 alpha:1];
    [lbl setContentHuggingPriority:UILayoutPriorityRequired forAxis:UILayoutConstraintAxisHorizontal];
    return lbl;
}

- (BOOL)isLandscape {
    return CGRectGetWidth(self.bounds) > CGRectGetHeight(self.bounds);
}

- (void)layoutSubviews {
    [super layoutSubviews];
    CGFloat w = CGRectGetWidth(self.bounds);
    CGFloat h = CGRectGetHeight(self.bounds);
    if (w <= 0 || h <= 0) return;

    UIEdgeInsets safe = self.safeAreaInsets;
    CGFloat tbW = MIN(w - 24, 380);
    _toolbar.frame = CGRectMake((w - tbW) * 0.5, MAX(12, safe.top + 8), tbW, 82);

    BOOL landscape = [self isLandscape];
    if (landscape != _lastLandscape || !CGSizeEqualToSize(self.bounds.size, _lastAppliedSize)) {
        _lastLandscape = landscape;
        _lastAppliedSize = self.bounds.size;
        _config = [PLGamepadLayoutConfig loadForLandscape:landscape];
        _scaleSlider.value = (float)_config.scale;
        _opacitySlider.value = (float)_config.opacity;
        // Clear cached base frames on rotation/size change so OnScreenControls fresh positions are captured
        [self clearCachedBaseFrames];
        [self reapplyLayout];
    }
}

- (void)clearCachedBaseFrames {
    UIView *sv = self.targetStreamView;
    if (!sv) return;
    for (CALayer *layer in sv.layer.sublayers) {
        objc_setAssociatedObject(layer, &PLGamepadBasePosKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        objc_setAssociatedObject(layer, &PLGamepadBaseBoundsKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    }
}

- (BOOL)isOnScreenControlLayer:(CALayer *)layer {
    if (!layer || layer.hidden) return NO;
    if ([layer isKindOfClass:AVSampleBufferDisplayLayer.class]) return NO;
    // Skip layers owned by UIView subviews of StreamView
    if ([layer.delegate isKindOfClass:UIView.class]) return NO;
    return layer.bounds.size.width > 4 && layer.bounds.size.height > 4;
}

- (void)reapplyLayout {
    UIView *sv = self.targetStreamView;
    if (!sv) return;
    CGFloat w = CGRectGetWidth(sv.bounds);
    CGFloat h = CGRectGetHeight(sv.bounds);
    if (w <= 0 || h <= 0) return;

    UIEdgeInsets safe = sv.safeAreaInsets;
    CGFloat bottomMargin = safe.bottom + self.bottomReservedHeight + 8;
    CGFloat leftMargin = MAX(8, safe.left + 6);
    CGFloat rightMargin = MAX(8, safe.right + 6);
    CGFloat topMargin = MAX(8, safe.top + 6);

    CGFloat dx = _config.offsetX * w;
    CGFloat dy = _config.offsetY * h;
    CGFloat scale = _config.scale;
    float opacity = (float)_config.opacity;

    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    for (CALayer *layer in sv.layer.sublayers) {
        if (![self isOnScreenControlLayer:layer]) continue;

        NSValue *basePosVal = objc_getAssociatedObject(layer, &PLGamepadBasePosKey);
        NSValue *baseBoundsVal = objc_getAssociatedObject(layer, &PLGamepadBaseBoundsKey);
        CGPoint basePos;
        CGRect baseBounds;
        if (basePosVal && baseBoundsVal) {
            basePos = basePosVal.CGPointValue;
            baseBounds = baseBoundsVal.CGRectValue;
        } else {
            basePos = layer.position;
            baseBounds = layer.bounds;
            objc_setAssociatedObject(layer, &PLGamepadBasePosKey, [NSValue valueWithCGPoint:basePos], OBJC_ASSOCIATION_RETAIN_NONATOMIC);
            objc_setAssociatedObject(layer, &PLGamepadBaseBoundsKey, [NSValue valueWithCGRect:baseBounds], OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        }

        CGFloat halfW = baseBounds.size.width * scale * 0.5;
        CGFloat halfH = baseBounds.size.height * scale * 0.5;
        // Shift layers in bottom half upward to avoid bottom shortcut bar & home indicator
        CGFloat safeShiftY = (basePos.y > h * 0.45) ? -self.bottomReservedHeight : 0;
        CGFloat targetX = basePos.x + dx;
        CGFloat targetY = basePos.y + dy + safeShiftY;

        targetX = MAX(leftMargin + halfW, MIN(w - rightMargin - halfW, targetX));
        targetY = MAX(topMargin + halfH, MIN(h - bottomMargin - halfH, targetY));

        layer.position = CGPointMake(targetX, targetY);
        layer.transform = CATransform3DMakeScale(scale, scale, 1.0);
        layer.opacity = opacity;
    }
    [CATransaction commit];
}

- (void)setBottomReservedHeight:(CGFloat)bottomReservedHeight {
    if (fabs(_bottomReservedHeight - bottomReservedHeight) < 0.5) return;
    _bottomReservedHeight = bottomReservedHeight;
    [self reapplyLayout];
}

- (void)setEditing:(BOOL)editing animated:(BOOL)animated {
    _editing = editing;
    self.userInteractionEnabled = editing;
    self.backgroundColor = editing ? [UIColor colorWithWhite:0 alpha:0.22] : UIColor.clearColor;
    if (editing) {
        _config = [PLGamepadLayoutConfig loadForLandscape:[self isLandscape]];
        _scaleSlider.value = (float)_config.scale;
        _opacitySlider.value = (float)_config.opacity;
        [self reapplyLayout];
    } else {
        [_config saveForLandscape:[self isLandscape]];
    }
    if (animated) {
        _toolbar.hidden = NO;
        [UIView animateWithDuration:0.18 animations:^{
            self->_toolbar.alpha = editing ? 1 : 0;
        } completion:^(__unused BOOL finished) {
            self->_toolbar.hidden = !editing;
        }];
    } else {
        _toolbar.hidden = !editing;
        _toolbar.alpha = editing ? 1 : 0;
    }
    if (!editing && self.onEditFinished) {
        self.onEditFinished();
    }
}

- (void)handleDrag:(UIPanGestureRecognizer *)pan {
    if (!_editing) return;
    CGFloat w = MAX(1, CGRectGetWidth(self.bounds));
    CGFloat h = MAX(1, CGRectGetHeight(self.bounds));
    if (pan.state == UIGestureRecognizerStateBegan) {
        _dragStartPoint = [pan locationInView:self];
        _dragStartOffsetX = _config.offsetX;
        _dragStartOffsetY = _config.offsetY;
    } else if (pan.state == UIGestureRecognizerStateChanged) {
        CGPoint cur = [pan locationInView:self];
        _config.offsetX = MAX(-0.25, MIN(0.25, _dragStartOffsetX + (cur.x - _dragStartPoint.x) / w));
        _config.offsetY = MAX(-0.35, MIN(0.25, _dragStartOffsetY + (cur.y - _dragStartPoint.y) / h));
        [self reapplyLayout];
    } else if (pan.state == UIGestureRecognizerStateEnded || pan.state == UIGestureRecognizerStateCancelled) {
        [_config saveForLandscape:[self isLandscape]];
    }
}

- (void)scaleChanged:(UISlider *)slider {
    _config.scale = slider.value;
    [self reapplyLayout];
    [_config saveForLandscape:[self isLandscape]];
}

- (void)opacityChanged:(UISlider *)slider {
    _config.opacity = slider.value;
    [self reapplyLayout];
    [_config saveForLandscape:[self isLandscape]];
}

- (void)resetCurrentOrientationLayout {
    BOOL landscape = [self isLandscape];
    [PLGamepadLayoutConfig resetForLandscape:landscape];
    _config = [PLGamepadLayoutConfig defaultConfig];
    _scaleSlider.value = (float)_config.scale;
    _opacitySlider.value = (float)_config.opacity;
    [self reapplyLayout];
}

- (void)doneTapped {
    [self setEditing:NO animated:YES];
}

@end
