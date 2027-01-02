#import "PLBottomShortcutBar.h"
#import "PLAndroidTheme.h"
#import "PLRightDock.h"

static NSString *const kPLBottomCustomShortcutsKey = @"piulink.stream.customShortcuts";
static const NSUInteger kPLBottomMaxCustomShortcuts = 24;
static const NSUInteger kPLBottomMaxLabelLength = 32;

@interface PLBottomShortcutBarView ()
@property (nonatomic, strong) UIVisualEffectView *glassView;
@property (nonatomic, strong) UIStackView *outerStack;
@property (nonatomic, strong) UIImageView *dragGripView;
@property (nonatomic, strong) UIScrollView *scrollView;
@property (nonatomic, strong) UIStackView *pillStack;
@property (nonatomic, strong) UIButton *moreButton;
@property (nonatomic, strong) UIButton *collapseButton;
@property (nonatomic, strong) UIButton *addButton;
@property (nonatomic, strong) NSArray<NSDictionary *> *builtInShortcuts;
@property (nonatomic, strong) NSArray<NSDictionary *> *extraShortcuts;
@property (nonatomic, strong) NSMutableArray<NSDictionary *> *customShortcuts;
@property (nonatomic, strong) NSMutableDictionary<NSNumber *, UIButton *> *modifierButtons;
@property (nonatomic, assign, readwrite) char armedModifiers;
@property (nonatomic, assign) BOOL expandedExtras;
@property (nonatomic, assign) CGPoint dragOffset;
@property (nonatomic, strong) NSLayoutConstraint *scrollWidthFitConstraint;
@end

@implementation PLBottomShortcutBarView

- (instancetype)initWithFrame:(CGRect)frame {
    if (self = [super initWithFrame:frame]) {
        self.translatesAutoresizingMaskIntoConstraints = NO;
        self.backgroundColor = UIColor.clearColor;
        self.clipsToBounds = NO;
        self.layer.shadowColor = [UIColor colorWithRed:0.05 green:0.10 blue:0.22 alpha:1.0].CGColor;
        self.layer.shadowOpacity = 0.22;
        self.layer.shadowRadius = 14.0;
        self.layer.shadowOffset = CGSizeMake(0, 4);

        // V6.6 floating shortcut bar: 7 primary keys + '•••' expands 5 extra keys (12 total) + custom chords
        _builtInShortcuts = @[
            @{@"label": @"Ctrl+C", @"vk": @(0x43), @"mods": @(2)},
            @{@"label": @"Ctrl+V", @"vk": @(0x56), @"mods": @(2)},
            @{@"label": @"Alt+Tab", @"vk": @(0x09), @"mods": @(4)},
            @{@"label": @"Win+D", @"vk": @(0x44), @"mods": @(8)},
            @{@"label": @"Esc", @"vk": @(0x1B), @"mods": @(0)},
            @{@"label": @"Ctrl+Z", @"vk": @(0x5A), @"mods": @(2)},
            @{@"label": @"Ctrl+S", @"vk": @(0x53), @"mods": @(2)},
        ];
        _extraShortcuts = @[
            @{@"label": @"Tab", @"vk": @(0x09), @"mods": @(0)},
            @{@"label": @"Ctrl+A", @"vk": @(0x41), @"mods": @(2)},
            @{@"label": @"Ctrl+Shift+Esc", @"vk": @(0x1B), @"mods": @(3)},
            @{@"label": @"Alt+F4", @"vk": @(0x73), @"mods": @(4)},
            @{@"label": PLClientText(@"Host Keyboard", @"主机键盘"), @"vk": @(0x4F), @"mods": @(10)},
        ];
        _customShortcuts = [NSMutableArray array];
        _modifierButtons = [NSMutableDictionary dictionary];
        _armedModifiers = 0;
        _expandedExtras = NO;

        BOOL solid = PLMatteSolid();
        _glassView = [[UIVisualEffectView alloc] initWithEffect:solid ? nil :
            [UIBlurEffect effectWithStyle:UIBlurEffectStyleSystemChromeMaterialLight]];
        _glassView.translatesAutoresizingMaskIntoConstraints = NO;
        _glassView.layer.cornerRadius = 22;
        _glassView.layer.cornerCurve = kCACornerCurveContinuous;
        _glassView.layer.borderWidth = 1;
        _glassView.clipsToBounds = YES;
        [self addSubview:_glassView];

        _outerStack = [[UIStackView alloc] init];
        _outerStack.translatesAutoresizingMaskIntoConstraints = NO;
        _outerStack.axis = UILayoutConstraintAxisHorizontal;
        _outerStack.alignment = UIStackViewAlignmentCenter;
        _outerStack.spacing = 6;
        [_glassView.contentView addSubview:_outerStack];

        UIImageSymbolConfiguration *gripCfg = [UIImageSymbolConfiguration configurationWithPointSize:14 weight:UIImageSymbolWeightMedium];
        UIImage *gripImg = [UIImage systemImageNamed:@"circle.grid.2x3.fill" withConfiguration:gripCfg]
            ?: [UIImage systemImageNamed:@"line.3.horizontal" withConfiguration:gripCfg];
        _dragGripView = [[UIImageView alloc] initWithImage:gripImg];
        _dragGripView.tintColor = [UIColor colorWithRed:0x47/255.0 green:0x55/255.0 blue:0x69/255.0 alpha:0.82];
        _dragGripView.contentMode = UIViewContentModeScaleAspectFit;
        _dragGripView.accessibilityLabel = PLClientText(@"Drag shortcut bar", @"拖动悬浮快捷键栏");
        [_dragGripView.widthAnchor constraintEqualToConstant:18].active = YES;
        [_dragGripView.heightAnchor constraintEqualToConstant:22].active = YES;
        [_outerStack addArrangedSubview:_dragGripView];

        _scrollView = [[UIScrollView alloc] init];
        _scrollView.showsHorizontalScrollIndicator = NO;
        _scrollView.showsVerticalScrollIndicator = NO;
        _scrollView.alwaysBounceHorizontal = YES;
        _scrollView.translatesAutoresizingMaskIntoConstraints = NO;
        [_scrollView setContentCompressionResistancePriority:UILayoutPriorityDefaultLow
                                                     forAxis:UILayoutConstraintAxisHorizontal];
        [_scrollView setContentHuggingPriority:UILayoutPriorityDefaultLow
                                       forAxis:UILayoutConstraintAxisHorizontal];

        _pillStack = [[UIStackView alloc] init];
        _pillStack.translatesAutoresizingMaskIntoConstraints = NO;
        _pillStack.axis = UILayoutConstraintAxisHorizontal;
        _pillStack.alignment = UIStackViewAlignmentCenter;
        _pillStack.spacing = 6;
        [_scrollView addSubview:_pillStack];

        [_outerStack addArrangedSubview:_scrollView];

        _moreButton = [self makeIconButton:@"ellipsis.circle.fill"
                                     label:PLClientText(@"More shortcuts", @"展开更多快捷键")
                                    action:@selector(toggleExpandExtras)];
        [_outerStack addArrangedSubview:_moreButton];

        _addButton = [self makeIconButton:@"plus.circle.fill"
                                    label:PLClientText(@"Add custom shortcut", @"添加自定义快捷键")
                                   action:@selector(presentAddShortcutDialog)];
        _addButton.hidden = NO;
        [_outerStack addArrangedSubview:_addButton];

        _collapseButton = [self makeIconButton:@"chevron.down.circle.fill"
                                         label:PLClientText(@"Collapse shortcut bar", @"收起快捷栏")
                                        action:@selector(toggleCollapse)];
        [_outerStack addArrangedSubview:_collapseButton];

        _scrollWidthFitConstraint = [_scrollView.frameLayoutGuide.widthAnchor constraintEqualToAnchor:_pillStack.widthAnchor];
        _scrollWidthFitConstraint.priority = UILayoutPriorityDefaultHigh;
        NSLayoutConstraint *minScrollWidth = [_scrollView.widthAnchor constraintGreaterThanOrEqualToConstant:120];
        minScrollWidth.priority = UILayoutPriorityDefaultHigh - 1;
        [NSLayoutConstraint activateConstraints:@[
            [_glassView.topAnchor constraintEqualToAnchor:self.topAnchor],
            [_glassView.bottomAnchor constraintEqualToAnchor:self.bottomAnchor],
            [_glassView.leadingAnchor constraintEqualToAnchor:self.leadingAnchor],
            [_glassView.trailingAnchor constraintEqualToAnchor:self.trailingAnchor],
            [_outerStack.topAnchor constraintEqualToAnchor:_glassView.contentView.topAnchor constant:5],
            [_outerStack.bottomAnchor constraintEqualToAnchor:_glassView.contentView.bottomAnchor constant:-5],
            [_outerStack.leadingAnchor constraintEqualToAnchor:_glassView.contentView.leadingAnchor constant:6],
            [_outerStack.trailingAnchor constraintEqualToAnchor:_glassView.contentView.trailingAnchor constant:-6],
            [_scrollView.heightAnchor constraintEqualToConstant:34],
            _scrollWidthFitConstraint,
            minScrollWidth,
            [_pillStack.topAnchor constraintEqualToAnchor:_scrollView.contentLayoutGuide.topAnchor],
            [_pillStack.bottomAnchor constraintEqualToAnchor:_scrollView.contentLayoutGuide.bottomAnchor],
            [_pillStack.leadingAnchor constraintEqualToAnchor:_scrollView.contentLayoutGuide.leadingAnchor],
            [_pillStack.trailingAnchor constraintEqualToAnchor:_scrollView.contentLayoutGuide.trailingAnchor],
            [_pillStack.heightAnchor constraintEqualToAnchor:_scrollView.frameLayoutGuide.heightAnchor],
        ]];

        UIPanGestureRecognizer *pan = [[UIPanGestureRecognizer alloc] initWithTarget:self action:@selector(handlePan:)];
        [self addGestureRecognizer:pan];

        [self updateAppearance];
        [self reloadShortcuts];

        NSNotificationCenter *nc = NSNotificationCenter.defaultCenter;
        [nc addObserver:self selector:@selector(handleAppWillDeactivate:) name:UIApplicationWillResignActiveNotification object:nil];
        if (@available(iOS 13.0, *)) {
            [nc addObserver:self selector:@selector(handleAppWillDeactivate:) name:UISceneWillDeactivateNotification object:nil];
        }
    }
    return self;
}

- (void)dealloc {
    [NSNotificationCenter.defaultCenter removeObserver:self];
}

- (void)willMoveToWindow:(UIWindow *)newWindow {
    [super willMoveToWindow:newWindow];
    if (!newWindow) {
        [self clearArmedModifiers];
    }
}

- (void)handleAppWillDeactivate:(NSNotification *)note {
    if (NSThread.isMainThread) {
        [self clearArmedModifiers];
    } else {
        dispatch_async(dispatch_get_main_queue(), ^{
            [self clearArmedModifiers];
        });
    }
}

- (UIButton *)makeIconButton:(NSString *)symbol label:(NSString *)label action:(SEL)action {
    UIButtonConfiguration *cfg = UIButtonConfiguration.plainButtonConfiguration;
    UIImageSymbolConfiguration *sym = [UIImageSymbolConfiguration configurationWithPointSize:16 weight:UIImageSymbolWeightSemibold];
    cfg.image = [UIImage systemImageNamed:symbol withConfiguration:sym];
    cfg.baseForegroundColor = [UIColor colorWithRed:0x33/255.0 green:0x41/255.0 blue:0x55/255.0 alpha:1.0];
    cfg.contentInsets = NSDirectionalEdgeInsetsMake(4, 4, 4, 4);
    UIButton *btn = [UIButton buttonWithConfiguration:cfg primaryAction:nil];
    btn.accessibilityLabel = label;
    [btn addTarget:self action:action forControlEvents:UIControlEventTouchUpInside];
    [btn.widthAnchor constraintEqualToConstant:32].active = YES;
    [btn.heightAnchor constraintEqualToConstant:32].active = YES;
    return btn;
}

- (void)updateAppearance {
    UIUserInterfaceStyle style = PLPreferredInterfaceStyle();
    self.overrideUserInterfaceStyle = style;
    BOOL isDark = style == UIUserInterfaceStyleDark ||
        (style == UIUserInterfaceStyleUnspecified && self.traitCollection.userInterfaceStyle == UIUserInterfaceStyleDark);
    if (!PLMatteSolid()) {
        _glassView.effect = [UIBlurEffect effectWithStyle:isDark ? UIBlurEffectStyleSystemChromeMaterialDark : UIBlurEffectStyleSystemChromeMaterialLight];
    }
    _glassView.contentView.backgroundColor = isDark
        ? [UIColor colorWithRed:0x18/255.0 green:0x1F/255.0 blue:0x2E/255.0 alpha:PLMatteSolid() ? 0.98 : 0.92]
        : [UIColor colorWithRed:0xF5/255.0 green:0xF7/255.0 blue:0xFB/255.0 alpha:PLMatteSolid() ? 0.98 : 0.95];
    _glassView.layer.borderColor = isDark
        ? [UIColor colorWithRed:1.0 green:1.0 blue:1.0 alpha:0.14].CGColor
        : [UIColor colorWithRed:0x0F/255.0 green:0x17/255.0 blue:0x2A/255.0 alpha:0.12].CGColor;
}

- (void)loadCustomShortcuts {
    [self.customShortcuts removeAllObjects];
    NSArray *saved = [NSUserDefaults.standardUserDefaults arrayForKey:kPLBottomCustomShortcutsKey];
    if ([saved isKindOfClass:NSArray.class]) {
        for (id item in saved) {
            if (self.customShortcuts.count >= kPLBottomMaxCustomShortcuts) break;
            if (![item isKindOfClass:NSDictionary.class] ||
                ![item[@"vk"] isKindOfClass:NSNumber.class]) {
                continue;
            }
            NSInteger vk = [item[@"vk"] integerValue];
            if (vk <= 0 || vk > 255) continue;
            NSInteger rawMods = [item[@"mods"] isKindOfClass:NSNumber.class] ? [item[@"mods"] integerValue] : 0;
            NSString *rawLabel = [item[@"label"] isKindOfClass:NSString.class] ? item[@"label"] : @"";
            NSString *cleanLabel = [rawLabel stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
            if (cleanLabel.length > kPLBottomMaxLabelLength) {
                cleanLabel = [cleanLabel substringToIndex:kPLBottomMaxLabelLength];
            }
            [self.customShortcuts addObject:[@{
                @"label": cleanLabel ?: @"",
                @"vk": @(vk),
                @"mods": @(rawMods & 0x0F),
            } mutableCopy]];
        }
    }
}

- (void)saveCustomShortcuts {
    [NSUserDefaults.standardUserDefaults setObject:[self.customShortcuts copy] forKey:kPLBottomCustomShortcutsKey];
}

- (void)reloadShortcuts {
    [self loadCustomShortcuts];
    [self.modifierButtons removeAllObjects];
    for (UIView *sub in self.pillStack.arrangedSubviews.copy) {
        [self.pillStack removeArrangedSubview:sub];
        [sub removeFromSuperview];
    }

    // Sticky modifier chips (Ctrl, Alt, Shift, Win) that arm and OR into the next tapped shortcut key
    NSArray<NSDictionary *> *modSpecs = @[
        @{@"label": @"Ctrl", @"mask": @(0x02)},
        @{@"label": @"Alt", @"mask": @(0x04)},
        @{@"label": @"Shift", @"mask": @(0x01)},
        @{@"label": @"Win", @"mask": @(0x08)},
    ];
    for (NSDictionary *spec in modSpecs) {
        char mask = (char)[spec[@"mask"] integerValue];
        UIButton *chip = [self makeModifierChipWithTitle:spec[@"label"] mask:mask];
        self.modifierButtons[@(mask)] = chip;
        [self.pillStack addArrangedSubview:chip];
    }
    UIView *modDivider = [[UIView alloc] initWithFrame:CGRectZero];
    modDivider.translatesAutoresizingMaskIntoConstraints = NO;
    modDivider.backgroundColor = [UIColor colorWithRed:0x0F/255.0 green:0x17/255.0 blue:0x2A/255.0 alpha:0.14];
    [modDivider.widthAnchor constraintEqualToConstant:1.0].active = YES;
    [modDivider.heightAnchor constraintEqualToConstant:18.0].active = YES;
    [self.pillStack addArrangedSubview:modDivider];

    NSInteger totalBuiltIn = (NSInteger)self.builtInShortcuts.count;
    for (NSInteger i = 0; i < totalBuiltIn; i++) {
        NSDictionary *entry = self.builtInShortcuts[(NSUInteger)i];
        UIButton *pill = [self makePillWithTitle:entry[@"label"] tag:i isCustom:NO];
        [self.pillStack addArrangedSubview:pill];
    }
    if (self.expandedExtras) {
        for (NSInteger i = 0; i < (NSInteger)self.extraShortcuts.count; i++) {
            NSDictionary *entry = self.extraShortcuts[(NSUInteger)i];
            UIButton *pill = [self makePillWithTitle:entry[@"label"] tag:500 + i isCustom:NO];
            [self.pillStack addArrangedSubview:pill];
        }
    }
    for (NSInteger i = 0; i < (NSInteger)self.customShortcuts.count; i++) {
        NSDictionary *entry = self.customShortcuts[(NSUInteger)i];
        NSString *title = [entry[@"label"] isKindOfClass:NSString.class] && ((NSString *)entry[@"label"]).length > 0
            ? entry[@"label"]
            : [PLRightDockConfig formatChordWithKeyCode:[entry[@"vk"] integerValue]
                                              modifiers:[entry[@"mods"] integerValue]];
        UIButton *pill = [self makePillWithTitle:title tag:1000 + i isCustom:YES];
        [self.pillStack addArrangedSubview:pill];
    }
    self.addButton.hidden = self.collapsed;
}

- (UIButton *)makeModifierChipWithTitle:(NSString *)title mask:(char)mask {
    UIButtonConfiguration *cfg = UIButtonConfiguration.filledButtonConfiguration;
    cfg.title = title;
    cfg.cornerStyle = UIButtonConfigurationCornerStyleCapsule;
    cfg.contentInsets = NSDirectionalEdgeInsetsMake(6, 10, 6, 10);
    cfg.background.strokeWidth = 1;
    cfg.titleTextAttributesTransformer = ^NSDictionary *(NSDictionary *incoming) {
        NSMutableDictionary *attrs = incoming.mutableCopy;
        attrs[NSFontAttributeName] = [UIFont systemFontOfSize:12 weight:UIFontWeightBold];
        return attrs;
    };
    UIButton *btn = [UIButton buttonWithConfiguration:cfg primaryAction:nil];
    [btn setContentCompressionResistancePriority:UILayoutPriorityRequired forAxis:UILayoutConstraintAxisHorizontal];
    [btn setContentHuggingPriority:UILayoutPriorityRequired forAxis:UILayoutConstraintAxisHorizontal];
    btn.tag = (NSInteger)mask;
    btn.accessibilityLabel = [NSString stringWithFormat:PLClientText(@"Sticky %@ modifier", @"粘滞 %@ 修饰键"), title];
    [btn addTarget:self action:@selector(handleModifierChipTap:) forControlEvents:UIControlEventTouchUpInside];
    [self applyModifierChipAppearance:btn armed:((self.armedModifiers & mask) != 0)];
    return btn;
}

- (void)applyModifierChipAppearance:(UIButton *)btn armed:(BOOL)armed {
    UIButtonConfiguration *cfg = btn.configuration ? [btn.configuration copy] : UIButtonConfiguration.filledButtonConfiguration;
    cfg.baseBackgroundColor = armed
        ? [UIColor colorWithRed:0x25/255.0 green:0x63/255.0 blue:0xEB/255.0 alpha:1.0]
        : [UIColor colorWithRed:1.0 green:1.0 blue:1.0 alpha:0.96];
    cfg.baseForegroundColor = armed
        ? UIColor.whiteColor
        : [UIColor colorWithRed:0x1E/255.0 green:0x29/255.0 blue:0x3B/255.0 alpha:1.0];
    cfg.background.strokeColor = armed
        ? [UIColor colorWithRed:0x1D/255.0 green:0x4E/255.0 blue:0xD8/255.0 alpha:0.95]
        : [UIColor colorWithRed:0x0F/255.0 green:0x17/255.0 blue:0x2A/255.0 alpha:0.14];
    btn.configuration = cfg;
    btn.selected = armed;
}

- (void)refreshModifierChips {
    for (NSNumber *key in self.modifierButtons) {
        char mask = (char)key.integerValue;
        UIButton *btn = self.modifierButtons[key];
        [self applyModifierChipAppearance:btn armed:((self.armedModifiers & mask) != 0)];
    }
}

- (void)clearArmedModifiers {
    if (self.armedModifiers == 0) return;
    self.armedModifiers = 0;
    [self refreshModifierChips];
}

- (void)handleModifierChipTap:(UIButton *)sender {
    char mask = (char)(sender.tag & 0x0F);
    if (mask == 0) return;
    self.armedModifiers ^= mask;
    [self refreshModifierChips];
}

- (UIButton *)makePillWithTitle:(NSString *)title tag:(NSInteger)tag isCustom:(BOOL)isCustom {
    UIButtonConfiguration *cfg = UIButtonConfiguration.filledButtonConfiguration;
    cfg.title = title;
    cfg.baseBackgroundColor = isCustom
        ? [UIColor colorWithRed:0xEF/255.0 green:0xF6/255.0 blue:0xFF/255.0 alpha:0.98]
        : [UIColor colorWithRed:1.0 green:1.0 blue:1.0 alpha:0.96];
    cfg.baseForegroundColor = isCustom
        ? [UIColor colorWithRed:0x1D/255.0 green:0x4E/255.0 blue:0xD8/255.0 alpha:1.0]
        : [UIColor colorWithRed:0x1E/255.0 green:0x29/255.0 blue:0x3B/255.0 alpha:1.0];
    cfg.cornerStyle = UIButtonConfigurationCornerStyleCapsule;
    cfg.contentInsets = NSDirectionalEdgeInsetsMake(6, 12, 6, 12);
    cfg.background.strokeColor = isCustom
        ? [UIColor colorWithRed:0x25/255.0 green:0x63/255.0 blue:0xEB/255.0 alpha:0.32]
        : [UIColor colorWithRed:0x0F/255.0 green:0x17/255.0 blue:0x2A/255.0 alpha:0.12];
    cfg.background.strokeWidth = 1;
    cfg.titleTextAttributesTransformer = ^NSDictionary *(NSDictionary *incoming) {
        NSMutableDictionary *attrs = incoming.mutableCopy;
        attrs[NSFontAttributeName] = [UIFont systemFontOfSize:12 weight:UIFontWeightSemibold];
        return attrs;
    };
    UIButton *btn = [UIButton buttonWithConfiguration:cfg primaryAction:nil];
    [btn setContentCompressionResistancePriority:UILayoutPriorityRequired forAxis:UILayoutConstraintAxisHorizontal];
    [btn setContentHuggingPriority:UILayoutPriorityRequired forAxis:UILayoutConstraintAxisHorizontal];
    btn.tag = tag;
    [btn addTarget:self action:@selector(handlePillTap:) forControlEvents:UIControlEventTouchUpInside];
    if (isCustom) {
        UILongPressGestureRecognizer *lp = [[UILongPressGestureRecognizer alloc]
            initWithTarget:self action:@selector(handleCustomLongPress:)];
        [btn addGestureRecognizer:lp];
    }
    return btn;
}

- (void)handlePillTap:(UIButton *)sender {
    NSDictionary *entry = nil;
    if (sender.tag >= 1000) {
        NSInteger idx = sender.tag - 1000;
        if (idx >= 0 && idx < (NSInteger)self.customShortcuts.count) {
            entry = self.customShortcuts[(NSUInteger)idx];
        }
    } else if (sender.tag >= 500) {
        NSInteger idx = sender.tag - 500;
        if (idx >= 0 && idx < (NSInteger)self.extraShortcuts.count) {
            entry = self.extraShortcuts[(NSUInteger)idx];
        }
    } else if (sender.tag >= 0 && sender.tag < (NSInteger)self.builtInShortcuts.count) {
        entry = self.builtInShortcuts[(NSUInteger)sender.tag];
    }
    if (!entry || !self.onSendChord) return;
    short vk = (short)[entry[@"vk"] integerValue];
    NSInteger m = [entry[@"mods"] integerValue];
    // Map PLRightDock modifier bits (1=Shift, 2=Ctrl, 4=Alt, 8=Win) to Moonlight MODIFIER_* bits
    char baseMods = (char)((m & 1 ? 0x01 : 0) | (m & 2 ? 0x02 : 0) | (m & 4 ? 0x04 : 0) | (m & 8 ? 0x08 : 0));
    char mods = (char)(baseMods | self.armedModifiers);
    self.onSendChord(vk, mods);
    [self clearArmedModifiers];
}

- (void)handleCustomLongPress:(UILongPressGestureRecognizer *)gesture {
    if (gesture.state != UIGestureRecognizerStateBegan) return;
    NSInteger idx = gesture.view.tag - 1000;
    if (idx < 0 || idx >= (NSInteger)self.customShortcuts.count) return;
    UIViewController *presenter = self.presenter;
    if (!presenter || presenter.presentedViewController) return;
    NSDictionary *entry = self.customShortcuts[(NSUInteger)idx];
    NSString *name = entry[@"label"] ?: [PLRightDockConfig formatChordWithKeyCode:[entry[@"vk"] integerValue]
                                                                        modifiers:[entry[@"mods"] integerValue]];
    UIAlertController *alert = [UIAlertController alertControllerWithTitle:PLClientText(@"Delete Shortcut", @"删除自定义快捷键")
        message:[NSString stringWithFormat:PLClientText(@"Remove \"%@\" from the bottom bar?", @"从底部快捷栏移除“%@”？"), name]
        preferredStyle:UIAlertControllerStyleAlert];
    [alert addAction:[UIAlertAction actionWithTitle:PLClientText(@"Cancel", @"取消") style:UIAlertActionStyleCancel handler:nil]];
    [alert addAction:[UIAlertAction actionWithTitle:PLClientText(@"Delete", @"删除") style:UIAlertActionStyleDestructive handler:^(UIAlertAction *a) {
        NSUInteger currentIdx = [self.customShortcuts indexOfObjectIdenticalTo:entry];
        if (currentIdx == NSNotFound) {
            currentIdx = [self.customShortcuts indexOfObject:entry];
        }
        if (currentIdx != NSNotFound) {
            [self.customShortcuts removeObjectAtIndex:currentIdx];
            [self saveCustomShortcuts];
            [self reloadShortcuts];
        }
    }]];
    [presenter presentViewController:alert animated:YES completion:nil];
}

- (void)toggleExpandExtras {
    self.expandedExtras = !self.expandedExtras;
    UIButtonConfiguration *cfg = [self.moreButton.configuration copy];
    cfg.baseForegroundColor = self.expandedExtras
        ? [UIColor colorWithRed:0x25/255.0 green:0x63/255.0 blue:0xEB/255.0 alpha:1.0]
        : [UIColor colorWithRed:0x33/255.0 green:0x41/255.0 blue:0x55/255.0 alpha:1.0];
    self.moreButton.configuration = cfg;
    [self reloadShortcuts];
}

- (void)toggleCollapse {
    [self setCollapsed:!self.collapsed animated:YES];
}

- (void)setCollapsed:(BOOL)collapsed animated:(BOOL)animated {
    _collapsed = collapsed;
    NSString *symbol = collapsed ? @"chevron.up.circle.fill" : @"chevron.down.circle.fill";
    UIButtonConfiguration *cfg = [self.collapseButton.configuration copy];
    UIImageSymbolConfiguration *sym = [UIImageSymbolConfiguration configurationWithPointSize:16 weight:UIImageSymbolWeightSemibold];
    cfg.image = [UIImage systemImageNamed:symbol withConfiguration:sym];
    self.collapseButton.configuration = cfg;
    void (^apply)(void) = ^{
        self.scrollWidthFitConstraint.active = !collapsed;
        self.dragGripView.hidden = collapsed;
        self.scrollView.hidden = collapsed;
        self.moreButton.hidden = collapsed;
        self.addButton.hidden = collapsed;
        [self layoutIfNeeded];
        [self clampToSafeArea];
    };
    if (animated && !PLMatteReducedMotion()) {
        [UIView animateWithDuration:0.22 animations:apply];
    } else {
        apply();
    }
}

- (void)layoutSubviews {
    [super layoutSubviews];
    [self clampToSafeArea];
}

- (void)safeAreaInsetsDidChange {
    [super safeAreaInsetsDidChange];
    [self clampToSafeArea];
}

- (void)resetDragOffset {
    self.dragOffset = CGPointZero;
    self.transform = CGAffineTransformIdentity;
}

- (void)clampToSafeArea {
    UIView *container = self.superview;
    if (!container || CGRectIsEmpty(container.bounds) || CGRectIsEmpty(self.bounds)) return;
    CGRect safeRect = UIEdgeInsetsInsetRect(container.bounds, container.safeAreaInsets);
    if (CGRectIsEmpty(safeRect)) {
        safeRect = container.safeAreaLayoutGuide.layoutFrame;
    }
    CGRect allowed = CGRectInset(safeRect, 6.0, 6.0);
    if (CGRectIsEmpty(allowed) || allowed.size.width < 40.0 || allowed.size.height < 36.0) return;

    CGSize barSize = self.bounds.size;
    CGRect baseFrame = CGRectMake(self.center.x - barSize.width * 0.5,
                                  self.center.y - barSize.height * 0.5,
                                  barSize.width,
                                  barSize.height);
    CGFloat minDx = CGRectGetMinX(allowed) - CGRectGetMinX(baseFrame);
    CGFloat maxDx = CGRectGetMaxX(allowed) - CGRectGetMaxX(baseFrame);
    CGFloat minDy = CGRectGetMinY(allowed) - CGRectGetMinY(baseFrame);
    CGFloat maxDy = CGRectGetMaxY(allowed) - CGRectGetMaxY(baseFrame);

    CGFloat clampedX = (minDx > maxDx) ? (minDx + maxDx) * 0.5 : MAX(minDx, MIN(maxDx, self.dragOffset.x));
    CGFloat clampedY = (minDy > maxDy) ? (minDy + maxDy) * 0.5 : MAX(minDy, MIN(maxDy, self.dragOffset.y));
    if (fabs(clampedX - self.dragOffset.x) > 0.25 || fabs(clampedY - self.dragOffset.y) > 0.25) {
        self.dragOffset = CGPointMake(clampedX, clampedY);
        self.transform = CGAffineTransformMakeTranslation(clampedX, clampedY);
    }
}

- (void)handlePan:(UIPanGestureRecognizer *)pan {
    if (!self.superview) return;
    if (pan.state == UIGestureRecognizerStateChanged) {
        CGPoint delta = [pan translationInView:self.superview];
        [pan setTranslation:CGPointZero inView:self.superview];
        self.dragOffset = CGPointMake(self.dragOffset.x + delta.x, self.dragOffset.y + delta.y);
        self.transform = CGAffineTransformMakeTranslation(self.dragOffset.x, self.dragOffset.y);
        [self clampToSafeArea];
    } else if (pan.state == UIGestureRecognizerStateEnded || pan.state == UIGestureRecognizerStateCancelled) {
        [self clampToSafeArea];
    }
}

- (void)presentAddShortcutDialog {
    UIViewController *presenter = self.presenter;
    if (!presenter || presenter.presentedViewController) return;
    if (self.customShortcuts.count >= kPLBottomMaxCustomShortcuts) {
        UIAlertController *limitAlert = [UIAlertController
            alertControllerWithTitle:PLClientText(@"Shortcut Limit Reached", @"快捷键数量已达上限")
                             message:PLClientText(@"You can keep up to 24 custom shortcuts. Long-press an existing shortcut to remove it first.", @"最多可添加 24 个自定义快捷键，请先长按删除已有快捷键后再添加。")
                      preferredStyle:UIAlertControllerStyleAlert];
        [limitAlert addAction:[UIAlertAction actionWithTitle:PLClientText(@"OK", @"知道了")
                                                       style:UIAlertActionStyleDefault
                                                     handler:nil]];
        [self presentAlertSerialized:limitAlert retryCount:0];
        return;
    }
    UIAlertController *sheet = [UIAlertController alertControllerWithTitle:PLClientText(@"Add Custom Shortcut", @"添加自定义快捷键")
        message:PLClientText(@"Pick a preset or create a custom key chord.", @"选择常用组合键或自定义组合键。")
        preferredStyle:UIAlertControllerStyleActionSheet];
    for (NSDictionary *preset in [PLRightDockConfig shortcutPresets]) {
        NSString *chord = [PLRightDockConfig formatChordWithKeyCode:[preset[@"vk"] integerValue]
                                                          modifiers:[preset[@"mods"] integerValue]];
        NSString *title = [NSString stringWithFormat:@"%@ (%@)", PLClientText(preset[@"en"], preset[@"zh"]), chord];
        [sheet addAction:[UIAlertAction actionWithTitle:title style:UIAlertActionStyleDefault handler:^(UIAlertAction *a) {
            [self addShortcutWithLabel:PLClientText(preset[@"en"], preset[@"zh"])
                                    vk:[preset[@"vk"] integerValue]
                                  mods:[preset[@"mods"] integerValue]];
        }]];
    }
    [sheet addAction:[UIAlertAction actionWithTitle:PLClientText(@"Custom Key Chord…", @"自定义组合键…")
                                              style:UIAlertActionStyleDefault
                                            handler:^(UIAlertAction *a) {
        dispatch_async(dispatch_get_main_queue(), ^{
            [self presentCustomChordPromptWithInitialChord:nil initialLabel:nil];
        });
    }]];
    [sheet addAction:[UIAlertAction actionWithTitle:PLClientText(@"Cancel", @"取消") style:UIAlertActionStyleCancel handler:nil]];
    sheet.popoverPresentationController.sourceView = self.addButton;
    sheet.popoverPresentationController.sourceRect = self.addButton.bounds;
    [presenter presentViewController:sheet animated:YES completion:nil];
}

- (void)presentAlertSerialized:(UIAlertController *)alert retryCount:(NSInteger)retryCount {
    if (!alert) return;
    if (!NSThread.isMainThread) {
        dispatch_async(dispatch_get_main_queue(), ^{
            [self presentAlertSerialized:alert retryCount:retryCount];
        });
        return;
    }
    UIViewController *presenter = self.presenter;
    if (!presenter || !presenter.viewIfLoaded.window) return;
    UIViewController *presented = presenter.presentedViewController;
    if (!presented) {
        [presenter presentViewController:alert animated:YES completion:nil];
        return;
    }
    if (presented.isBeingDismissed) {
        id<UIViewControllerTransitionCoordinator> transition =
            presented.transitionCoordinator ?: presenter.transitionCoordinator;
        if (transition) {
            __weak typeof(self) weakSelf = self;
            [transition animateAlongsideTransition:nil completion:^(__unused id<UIViewControllerTransitionCoordinatorContext> ctx) {
                [weakSelf presentAlertSerialized:alert retryCount:retryCount + 1];
            }];
            return;
        }
    }
    if (retryCount < 10 && (presented.isBeingDismissed || [presented isKindOfClass:UIAlertController.class])) {
        __weak typeof(self) weakSelf = self;
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(50 * NSEC_PER_MSEC)), dispatch_get_main_queue(), ^{
            [weakSelf presentAlertSerialized:alert retryCount:retryCount + 1];
        });
    }
}

- (void)presentCustomChordPrompt {
    [self presentCustomChordPromptWithInitialChord:nil initialLabel:nil];
}

- (void)presentCustomChordPromptWithInitialChord:(nullable NSString *)initialChord
                                    initialLabel:(nullable NSString *)initialLabel {
    UIViewController *presenter = self.presenter;
    if (!presenter) return;
    UIViewController *presented = presenter.presentedViewController;
    if (presented && !presented.isBeingDismissed && ![presented isKindOfClass:UIAlertController.class]) {
        return;
    }
    if (self.customShortcuts.count >= kPLBottomMaxCustomShortcuts) {
        UIAlertController *limitAlert = [UIAlertController
            alertControllerWithTitle:PLClientText(@"Shortcut limit reached", @"自定义快捷键已达上限")
            message:[NSString stringWithFormat:PLClientText(@"Up to %ld custom shortcuts can be saved. Remove an existing shortcut first.",
                                                            @"最多可保存 %ld 个自定义快捷键，请先长按删除现有按键后再添加。"),
                     (long)kPLBottomMaxCustomShortcuts]
            preferredStyle:UIAlertControllerStyleAlert];
        [limitAlert addAction:[UIAlertAction actionWithTitle:PLClientText(@"OK", @"确定") style:UIAlertActionStyleDefault handler:nil]];
        [self presentAlertSerialized:limitAlert retryCount:0];
        return;
    }
    UIAlertController *alert = [UIAlertController alertControllerWithTitle:PLClientText(@"Custom Chord", @"自定义组合键")
        message:PLClientText(@"Enter one primary key with optional modifiers (e.g. Ctrl+Shift+T, Alt+F4), and optional label.",
                             @"输入单个主键及可选修饰键（如 Ctrl+Shift+T、Alt+F4）及可选名称。")
        preferredStyle:UIAlertControllerStyleAlert];
    [alert addTextFieldWithConfigurationHandler:^(UITextField *tf) {
        tf.placeholder = @"Ctrl+Shift+T";
        tf.text = initialChord ?: @"";
        tf.autocapitalizationType = UITextAutocapitalizationTypeNone;
        tf.autocorrectionType = UITextAutocorrectionTypeNo;
    }];
    [alert addTextFieldWithConfigurationHandler:^(UITextField *tf) {
        tf.placeholder = PLClientText(@"Label (optional)", @"显示名称（可选）");
        tf.text = initialLabel ?: @"";
    }];
    [alert addAction:[UIAlertAction actionWithTitle:PLClientText(@"Cancel", @"取消") style:UIAlertActionStyleCancel handler:nil]];
    __weak typeof(self) weakSelf = self;
    [alert addAction:[UIAlertAction actionWithTitle:PLClientText(@"Add", @"添加") style:UIAlertActionStyleDefault handler:^(UIAlertAction *a) {
        __strong typeof(weakSelf) strongSelf = weakSelf;
        if (!strongSelf) return;
        [alert.view endEditing:YES];
        NSString *rawChord = [alert.textFields.firstObject.text stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet] ?: @"";
        NSString *label = [alert.textFields.lastObject.text stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet] ?: @"";
        NSInteger mods = 0;
        NSInteger vk = 0;
        NSInteger primaryKeyCount = 0;
        BOOL hasEmptyToken = NO;
        NSMutableArray<NSString *> *unknownTokens = [NSMutableArray array];
        if (rawChord.length > 0) {
            for (NSString *part in [rawChord componentsSeparatedByString:@"+"]) {
                NSString *trimmed = [part stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
                if (!trimmed.length) {
                    hasEmptyToken = YES;
                    continue;
                }
                NSString *tok = [trimmed lowercaseString];
                if ([tok isEqualToString:@"ctrl"] || [tok isEqualToString:@"control"]) { mods |= 2; continue; }
                if ([tok isEqualToString:@"alt"] || [tok isEqualToString:@"opt"] || [tok isEqualToString:@"option"]) { mods |= 4; continue; }
                if ([tok isEqualToString:@"shift"]) { mods |= 1; continue; }
                if ([tok isEqualToString:@"win"] || [tok isEqualToString:@"cmd"] || [tok isEqualToString:@"meta"]) { mods |= 8; continue; }
                NSInteger matchedVk = 0;
                for (NSDictionary *entry in [PLRightDockConfig availableKeys]) {
                    if ([[entry[@"label"] lowercaseString] isEqualToString:tok]) {
                        matchedVk = [entry[@"vk"] integerValue];
                        break;
                    }
                }
                if (matchedVk > 0) {
                    vk = matchedVk;
                    primaryKeyCount += 1;
                } else {
                    [unknownTokens addObject:trimmed];
                }
            }
        }
        NSString *errorMsg = nil;
        if (!rawChord.length || hasEmptyToken) {
            errorMsg = PLClientText(@"Please enter a valid key chord without empty '+' parts (e.g. Ctrl+Shift+T).",
                                    @"请输入格式正确的组合键，不要包含多余的「+」（例如 Ctrl+Shift+T）。");
        } else if (unknownTokens.count > 0) {
            NSString *joined = [unknownTokens componentsJoinedByString:@", "];
            errorMsg = [NSString stringWithFormat:PLClientText(@"Unrecognized key token: %@. Use modifiers (Ctrl/Alt/Shift/Win) plus one valid key.",
                                                               @"无法识别按键：%@。请使用修饰键（Ctrl/Alt/Shift/Win）搭配单个有效按键。"),
                        joined];
        } else if (primaryKeyCount == 0 || vk <= 0) {
            errorMsg = PLClientText(@"Please include one primary key such as T, F5, or 1 (modifiers alone are not supported).",
                                    @"请包含一个普通主键（如 T、F5、1），不支持仅输入修饰键。");
        } else if (primaryKeyCount > 1) {
            errorMsg = PLClientText(@"Only one primary key is supported per shortcut chord (combine with Ctrl/Alt/Shift/Win).",
                                    @"每个自定义组合键仅支持 1 个普通主键（可搭配 Ctrl/Alt/Shift/Win 修饰键）。");
        }
        if (errorMsg) {
            UIAlertController *errAlert = [UIAlertController
                alertControllerWithTitle:PLClientText(@"Invalid key chord", @"组合键格式无效")
                message:errorMsg
                preferredStyle:UIAlertControllerStyleAlert];
            [errAlert addAction:[UIAlertAction actionWithTitle:PLClientText(@"Edit", @"修改") style:UIAlertActionStyleDefault handler:^(UIAlertAction *retry) {
                [strongSelf presentCustomChordPromptWithInitialChord:rawChord initialLabel:label];
            }]];
            [errAlert addAction:[UIAlertAction actionWithTitle:PLClientText(@"Cancel", @"取消") style:UIAlertActionStyleCancel handler:nil]];
            [strongSelf presentAlertSerialized:errAlert retryCount:0];
            return;
        }
        NSString *finalLabel = label.length > 0 ? label : [PLRightDockConfig formatChordWithKeyCode:vk modifiers:mods];
        [strongSelf addShortcutWithLabel:finalLabel vk:vk mods:mods];
    }]];
    [self presentAlertSerialized:alert retryCount:0];
}

- (void)addShortcutWithLabel:(NSString *)label vk:(NSInteger)vk mods:(NSInteger)mods {
    if (vk <= 0 || vk > 255) return;
    if (self.customShortcuts.count >= kPLBottomMaxCustomShortcuts) return;
    NSString *cleanLabel = [label isKindOfClass:NSString.class]
        ? [label stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet]
        : @"";
    if (cleanLabel.length > kPLBottomMaxLabelLength) {
        cleanLabel = [cleanLabel substringToIndex:kPLBottomMaxLabelLength];
    }
    [self.customShortcuts addObject:@{
        @"label": cleanLabel ?: @"",
        @"vk": @(vk),
        @"mods": @(mods & 0x0F),
    }];
    [self saveCustomShortcuts];
    [self reloadShortcuts];
}

@end
