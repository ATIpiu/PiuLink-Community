#import "PLShortcutBar.h"
#import "PLRightDock.h"

static NSString *const PLShortcutBarCustomKey = @"PiuLink.ShortcutBar.CustomItems.v1";
static NSString *const PLShortcutBarCollapsedKey = @"PiuLink.ShortcutBar.Collapsed.v1";
static NSString *const PLShortcutBarOffsetYKey = @"PiuLink.ShortcutBar.OffsetY.v1";

// Limelight modifier bitmasks
static const char PLModShift = 0x01;
static const char PLModCtrl  = 0x02;
static const char PLModAlt   = 0x04;
static const char PLModMeta  = 0x08;

@implementation PLShortcutChordItem

+ (instancetype)builtInWithLabel:(NSString *)label keyCode:(NSInteger)keyCode modifiers:(NSInteger)modifiers {
    PLShortcutChordItem *item = [PLShortcutChordItem new];
    item.chordId = [NSString stringWithFormat:@"builtin_%ld_%ld", (long)modifiers, (long)keyCode];
    item.label = label;
    item.keyCode = keyCode;
    item.modifiers = modifiers;
    item.builtIn = YES;
    return item;
}

+ (instancetype)customWithLabel:(NSString *)label keyCode:(NSInteger)keyCode modifiers:(NSInteger)modifiers {
    PLShortcutChordItem *item = [PLShortcutChordItem new];
    item.chordId = NSUUID.UUID.UUIDString;
    item.label = label.length ? label : [PLRightDockConfig formatChordWithKeyCode:keyCode modifiers:modifiers];
    item.keyCode = keyCode;
    item.modifiers = modifiers;
    item.builtIn = NO;
    return item;
}

- (NSDictionary *)toDictionary {
    return @{
        @"id": self.chordId ?: NSUUID.UUID.UUIDString,
        @"label": self.label ?: @"",
        @"keyCode": @(self.keyCode),
        @"modifiers": @(self.modifiers),
    };
}

+ (nullable instancetype)fromDictionary:(NSDictionary *)dict {
    if (![dict isKindOfClass:NSDictionary.class]) return nil;
    NSInteger keyCode = [dict[@"keyCode"] integerValue];
    if (keyCode <= 0) return nil;
    PLShortcutChordItem *item = [PLShortcutChordItem new];
    item.chordId = [dict[@"id"] isKindOfClass:NSString.class] ? dict[@"id"] : NSUUID.UUID.UUIDString;
    item.modifiers = [dict[@"modifiers"] integerValue];
    item.keyCode = keyCode;
    NSString *lbl = [dict[@"label"] isKindOfClass:NSString.class] ? dict[@"label"] : nil;
    item.label = lbl.length ? lbl : [PLRightDockConfig formatChordWithKeyCode:keyCode modifiers:item.modifiers];
    item.builtIn = NO;
    return item;
}

@end

#pragma mark - Add Custom Shortcut Modal

@interface PLShortcutBarAddController : UITableViewController
@property (nonatomic, copy, nullable) void (^onCreated)(PLShortcutChordItem *item);
@end

@implementation PLShortcutBarAddController {
    UITextField *_labelField;
    NSInteger _selectedModifiers;
    NSInteger _selectedKeyIndex;
    NSArray<NSDictionary<NSString *, id> *> *_keys;
}

- (instancetype)init {
    self = [super initWithStyle:UITableViewStyleInsetGrouped];
    if (self) {
        _keys = [PLRightDockConfig availableKeys];
        _selectedModifiers = 2; // Default Ctrl
        _selectedKeyIndex = 0;
    }
    return self;
}

- (void)viewDidLoad {
    [super viewDidLoad];
    self.title = @"添加快捷组合键";
    self.navigationItem.leftBarButtonItem = [[UIBarButtonItem alloc] initWithTitle:@"取消"
                                                                             style:UIBarButtonItemStylePlain
                                                                            target:self
                                                                            action:@selector(cancelTapped)];
    self.navigationItem.rightBarButtonItem = [[UIBarButtonItem alloc] initWithTitle:@"添加"
                                                                              style:UIBarButtonItemStyleDone
                                                                             target:self
                                                                             action:@selector(saveTapped)];
}

- (void)cancelTapped {
    [self dismissViewControllerAnimated:YES completion:nil];
}

- (void)saveTapped {
    NSDictionary *entry = _keys[_selectedKeyIndex < (NSInteger)_keys.count ? _selectedKeyIndex : 0];
    NSInteger vk = [entry[@"vk"] integerValue];
    NSString *label = [_labelField.text stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    PLShortcutChordItem *item = [PLShortcutChordItem customWithLabel:label keyCode:vk modifiers:_selectedModifiers];
    if (self.onCreated) self.onCreated(item);
    [self dismissViewControllerAnimated:YES completion:nil];
}

- (NSInteger)numberOfSectionsInTableView:(UITableView *)tableView {
    return 3;
}

- (NSString *)tableView:(UITableView *)tableView titleForHeaderInSection:(NSInteger)section {
    if (section == 0) return @"显示名称（可选）";
    if (section == 1) return @"修饰键（可多选）";
    return @"主按键";
}

- (NSInteger)tableView:(UITableView *)tableView numberOfRowsInSection:(NSInteger)section {
    if (section == 0) return 1;
    if (section == 1) return 4;
    return (NSInteger)_keys.count;
}

- (UITableViewCell *)tableView:(UITableView *)tableView cellForRowAtIndexPath:(NSIndexPath *)indexPath {
    if (indexPath.section == 0) {
        UITableViewCell *cell = [[UITableViewCell alloc] initWithStyle:UITableViewCellStyleDefault reuseIdentifier:nil];
        cell.selectionStyle = UITableViewCellSelectionStyleNone;
        if (!_labelField) {
            _labelField = [[UITextField alloc] initWithFrame:CGRectZero];
            _labelField.translatesAutoresizingMaskIntoConstraints = NO;
            _labelField.placeholder = @"留空则自动显示组合键名";
            _labelField.clearButtonMode = UITextFieldViewModeWhileEditing;
        }
        [cell.contentView addSubview:_labelField];
        [NSLayoutConstraint activateConstraints:@[
            [_labelField.leadingAnchor constraintEqualToAnchor:cell.contentView.leadingAnchor constant:16],
            [_labelField.trailingAnchor constraintEqualToAnchor:cell.contentView.trailingAnchor constant:-16],
            [_labelField.topAnchor constraintEqualToAnchor:cell.contentView.topAnchor constant:10],
            [_labelField.bottomAnchor constraintEqualToAnchor:cell.contentView.bottomAnchor constant:-10],
        ]];
        return cell;
    }
    UITableViewCell *cell = [tableView dequeueReusableCellWithIdentifier:@"opt"];
    if (!cell) {
        cell = [[UITableViewCell alloc] initWithStyle:UITableViewCellStyleDefault reuseIdentifier:@"opt"];
    }
    if (indexPath.section == 1) {
        NSArray<NSString *> *names = @[@"Ctrl", @"Alt", @"Shift", @"Win"];
        NSInteger masks[4] = { 2, 4, 1, 8 };
        cell.textLabel.text = names[indexPath.row];
        BOOL on = (_selectedModifiers & masks[indexPath.row]) != 0;
        cell.accessoryType = on ? UITableViewCellAccessoryCheckmark : UITableViewCellAccessoryNone;
    } else {
        NSDictionary *entry = _keys[indexPath.row];
        cell.textLabel.text = entry[@"label"];
        cell.accessoryType = (indexPath.row == _selectedKeyIndex) ? UITableViewCellAccessoryCheckmark : UITableViewCellAccessoryNone;
    }
    return cell;
}

- (void)tableView:(UITableView *)tableView didSelectRowAtIndexPath:(NSIndexPath *)indexPath {
    [tableView deselectRowAtIndexPath:indexPath animated:YES];
    if (indexPath.section == 1) {
        NSInteger masks[4] = { 2, 4, 1, 8 };
        _selectedModifiers ^= masks[indexPath.row];
        [tableView reloadRowsAtIndexPaths:@[indexPath] withRowAnimation:UITableViewRowAnimationNone];
    } else if (indexPath.section == 2) {
        NSInteger old = _selectedKeyIndex;
        _selectedKeyIndex = indexPath.row;
        NSMutableArray *paths = [NSMutableArray arrayWithObject:indexPath];
        if (old != _selectedKeyIndex) {
            [paths addObject:[NSIndexPath indexPathForRow:old inSection:2]];
        }
        [tableView reloadRowsAtIndexPaths:paths withRowAnimation:UITableViewRowAnimationNone];
    }
}

@end

#pragma mark - PLShortcutBarView

@implementation PLShortcutBarView {
    UIView *_barContainer;
    UIButton *_collapsePill;
    UIButton *_dragHandle;
    UIButton *_collapseInsideBtn;
    UIScrollView *_scrollView;
    UIStackView *_chipsStack;
    NSMutableArray<PLShortcutChordItem *> *_customItems;
    NSMutableDictionary<NSNumber *, UIButton *> *_modifierButtons;
    char _stickyModifiers;
    BOOL _collapsed;
    CGFloat _verticalOffset; // >= 0 upward offset from bottom safe area
    CGFloat _dragStartOffset;
}

- (instancetype)initWithFrame:(CGRect)frame {
    self = [super initWithFrame:frame];
    if (self) {
        self.backgroundColor = UIColor.clearColor;
        self.multipleTouchEnabled = YES;
        self.exclusiveTouch = NO;
        _modifierButtons = [NSMutableDictionary dictionary];
        _customItems = [self loadCustomItems];
        _collapsed = [NSUserDefaults.standardUserDefaults boolForKey:PLShortcutBarCollapsedKey];
        _verticalOffset = (CGFloat)[NSUserDefaults.standardUserDefaults doubleForKey:PLShortcutBarOffsetYKey];
        if (_verticalOffset < 0) _verticalOffset = 0;

        [self buildViews];
        [self rebuildChips];
        [self updateCollapsedAppearanceAnimated:NO];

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
        [self releaseStickyModifiers];
    }
}

- (void)handleAppWillDeactivate:(NSNotification *)note {
    if (NSThread.isMainThread) {
        [self releaseStickyModifiers];
    } else {
        dispatch_async(dispatch_get_main_queue(), ^{
            [self releaseStickyModifiers];
        });
    }
}

- (NSArray<PLShortcutChordItem *> *)builtInItems {
    return @[
        [PLShortcutChordItem builtInWithLabel:@"Esc" keyCode:0x1B modifiers:0],
        [PLShortcutChordItem builtInWithLabel:@"Tab" keyCode:0x09 modifiers:0],
        [PLShortcutChordItem builtInWithLabel:@"Ctrl+C" keyCode:0x43 modifiers:2],
        [PLShortcutChordItem builtInWithLabel:@"Ctrl+V" keyCode:0x56 modifiers:2],
        [PLShortcutChordItem builtInWithLabel:@"Ctrl+Z" keyCode:0x5A modifiers:2],
        [PLShortcutChordItem builtInWithLabel:@"Alt+Tab" keyCode:0x09 modifiers:4],
        [PLShortcutChordItem builtInWithLabel:@"Win+D" keyCode:0x44 modifiers:8],
        [PLShortcutChordItem builtInWithLabel:@"Alt+F4" keyCode:0x73 modifiers:4],
        [PLShortcutChordItem builtInWithLabel:@"任务管理器" keyCode:0x1B modifiers:3],
        [PLShortcutChordItem builtInWithLabel:@"Ctrl+Alt+Del" keyCode:0x2E modifiers:6],
    ];
}

- (NSMutableArray<PLShortcutChordItem *> *)loadCustomItems {
    NSArray *raw = [NSUserDefaults.standardUserDefaults arrayForKey:PLShortcutBarCustomKey];
    NSMutableArray<PLShortcutChordItem *> *items = [NSMutableArray array];
    if ([raw isKindOfClass:NSArray.class]) {
        for (id obj in raw) {
            PLShortcutChordItem *item = [PLShortcutChordItem fromDictionary:obj];
            if (item) [items addObject:item];
        }
    }
    return items;
}

- (void)saveCustomItems {
    NSMutableArray *serialized = [NSMutableArray arrayWithCapacity:_customItems.count];
    for (PLShortcutChordItem *item in _customItems) {
        [serialized addObject:[item toDictionary]];
    }
    [NSUserDefaults.standardUserDefaults setObject:serialized forKey:PLShortcutBarCustomKey];
}

- (void)buildViews {
    // Collapsed small pill (⌄ / ⌃) at bottom center
    _collapsePill = [UIButton buttonWithType:UIButtonTypeSystem];
    _collapsePill.backgroundColor = [UIColor colorWithRed:18/255.0 green:23/255.0 blue:34/255.0 alpha:0.86];
    _collapsePill.layer.cornerRadius = 13;
    _collapsePill.layer.borderWidth = 1;
    _collapsePill.layer.borderColor = [UIColor colorWithWhite:1 alpha:0.18].CGColor;
    [_collapsePill setTitle:@"⌃ 快捷栏" forState:UIControlStateNormal];
    [_collapsePill setTitleColor:[UIColor colorWithWhite:0.94 alpha:1] forState:UIControlStateNormal];
    _collapsePill.titleLabel.font = [UIFont systemFontOfSize:11 weight:UIFontWeightSemibold];
    _collapsePill.accessibilityIdentifier = @"piulink.stream.shortcut-bar.expand";
    [_collapsePill addTarget:self action:@selector(expandTapped) forControlEvents:UIControlEventTouchUpInside];
    [self addSubview:_collapsePill];

    // Expanded bar container
    _barContainer = [[UIView alloc] initWithFrame:CGRectZero];
    _barContainer.backgroundColor = [UIColor colorWithRed:15/255.0 green:20/255.0 blue:31/255.0 alpha:0.88];
    _barContainer.layer.cornerRadius = 14;
    _barContainer.layer.borderWidth = 1;
    _barContainer.layer.borderColor = [UIColor colorWithWhite:1 alpha:0.16].CGColor;
    _barContainer.clipsToBounds = YES;
    [self addSubview:_barContainer];

    // Collapse button inside bar (⌄)
    _collapseInsideBtn = [UIButton buttonWithType:UIButtonTypeSystem];
    [_collapseInsideBtn setTitle:@"⌄" forState:UIControlStateNormal];
    [_collapseInsideBtn setTitleColor:[UIColor colorWithWhite:0.86 alpha:1] forState:UIControlStateNormal];
    _collapseInsideBtn.titleLabel.font = [UIFont systemFontOfSize:17 weight:UIFontWeightBold];
    _collapseInsideBtn.accessibilityLabel = @"收起快捷栏";
    [_collapseInsideBtn addTarget:self action:@selector(collapseTapped) forControlEvents:UIControlEventTouchUpInside];
    [_barContainer addSubview:_collapseInsideBtn];

    // Vertical drag handle (↕)
    _dragHandle = [UIButton buttonWithType:UIButtonTypeSystem];
    [_dragHandle setTitle:@"↕" forState:UIControlStateNormal];
    [_dragHandle setTitleColor:[UIColor colorWithWhite:0.75 alpha:1] forState:UIControlStateNormal];
    _dragHandle.titleLabel.font = [UIFont systemFontOfSize:14 weight:UIFontWeightBold];
    _dragHandle.accessibilityLabel = @"拖动调整快捷栏高度";
    UIPanGestureRecognizer *pan = [[UIPanGestureRecognizer alloc] initWithTarget:self action:@selector(handleVerticalDrag:)];
    [_dragHandle addGestureRecognizer:pan];
    [_barContainer addSubview:_dragHandle];

    // Scrollable chips strip
    _scrollView = [[UIScrollView alloc] initWithFrame:CGRectZero];
    _scrollView.showsHorizontalScrollIndicator = NO;
    _scrollView.showsVerticalScrollIndicator = NO;
    _scrollView.alwaysBounceHorizontal = YES;
    _scrollView.delaysContentTouches = NO;
    [_barContainer addSubview:_scrollView];

    _chipsStack = [[UIStackView alloc] initWithFrame:CGRectZero];
    _chipsStack.axis = UILayoutConstraintAxisHorizontal;
    _chipsStack.alignment = UIStackViewAlignmentCenter;
    _chipsStack.spacing = 6;
    _chipsStack.translatesAutoresizingMaskIntoConstraints = NO;
    [_scrollView addSubview:_chipsStack];
    [NSLayoutConstraint activateConstraints:@[
        [_chipsStack.leadingAnchor constraintEqualToAnchor:_scrollView.contentLayoutGuide.leadingAnchor constant:4],
        [_chipsStack.trailingAnchor constraintEqualToAnchor:_scrollView.contentLayoutGuide.trailingAnchor constant:-6],
        [_chipsStack.topAnchor constraintEqualToAnchor:_scrollView.contentLayoutGuide.topAnchor],
        [_chipsStack.bottomAnchor constraintEqualToAnchor:_scrollView.contentLayoutGuide.bottomAnchor],
        [_chipsStack.heightAnchor constraintEqualToAnchor:_scrollView.frameLayoutGuide.heightAnchor],
    ]];
}

- (UIButton *)makeChipButtonWithTitle:(NSString *)title accent:(BOOL)accent {
    UIButton *btn = [UIButton buttonWithType:UIButtonTypeCustom];
    btn.translatesAutoresizingMaskIntoConstraints = NO;
    btn.layer.cornerRadius = 8;
    btn.layer.borderWidth = 1;
    btn.backgroundColor = accent
        ? [UIColor colorWithRed:50/255.0 green:97/255.0 blue:231/255.0 alpha:0.95]
        : [UIColor colorWithRed:34/255.0 green:44/255.0 blue:62/255.0 alpha:0.95];
    btn.layer.borderColor = accent
        ? [UIColor colorWithRed:110/255.0 green:156/255.0 blue:255/255.0 alpha:0.6].CGColor
        : [UIColor colorWithWhite:1 alpha:0.14].CGColor;
    [btn setTitle:title forState:UIControlStateNormal];
    [btn setTitleColor:UIColor.whiteColor forState:UIControlStateNormal];
    btn.titleLabel.font = [UIFont systemFontOfSize:12 weight:UIFontWeightSemibold];
    btn.contentEdgeInsets = UIEdgeInsetsMake(0, 10, 0, 10);
    [btn.heightAnchor constraintEqualToConstant:28].active = YES;
    return btn;
}

- (void)rebuildChips {
    for (UIView *v in [_chipsStack.arrangedSubviews copy]) {
        [_chipsStack removeArrangedSubview:v];
        [v removeFromSuperview];
    }
    [_modifierButtons removeAllObjects];

    // Sticky modifier chips
    NSArray<NSDictionary *> *mods = @[
        @{@"label": @"Ctrl",  @"mask": @(PLModCtrl)},
        @{@"label": @"Alt",   @"mask": @(PLModAlt)},
        @{@"label": @"Shift", @"mask": @(PLModShift)},
        @{@"label": @"Win",   @"mask": @(PLModMeta)},
    ];
    for (NSDictionary *m in mods) {
        char mask = (char)[m[@"mask"] intValue];
        BOOL active = (_stickyModifiers & mask) != 0;
        UIButton *btn = [self makeChipButtonWithTitle:m[@"label"] accent:active];
        btn.tag = mask;
        [btn addTarget:self action:@selector(modifierChipTapped:) forControlEvents:UIControlEventTouchUpInside];
        _modifierButtons[@(mask)] = btn;
        [_chipsStack addArrangedSubview:btn];
    }

    // Visual divider
    UIView *div = [[UIView alloc] initWithFrame:CGRectZero];
    div.translatesAutoresizingMaskIntoConstraints = NO;
    div.backgroundColor = [UIColor colorWithWhite:1 alpha:0.16];
    [div.widthAnchor constraintEqualToConstant:1].active = YES;
    [div.heightAnchor constraintEqualToConstant:18].active = YES;
    [_chipsStack addArrangedSubview:div];

    // Built-in shortcuts
    NSArray<PLShortcutChordItem *> *builtIns = [self builtInItems];
    for (NSUInteger i = 0; i < builtIns.count; i++) {
        PLShortcutChordItem *item = builtIns[i];
        UIButton *btn = [self makeChipButtonWithTitle:item.label accent:NO];
        btn.tag = (NSInteger)i;
        [btn addTarget:self action:@selector(builtInChipTapped:) forControlEvents:UIControlEventTouchUpInside];
        [_chipsStack addArrangedSubview:btn];
    }

    // User custom shortcuts (long-press to delete)
    for (NSUInteger i = 0; i < _customItems.count; i++) {
        PLShortcutChordItem *item = _customItems[i];
        UIButton *btn = [self makeChipButtonWithTitle:item.label accent:NO];
        btn.backgroundColor = [UIColor colorWithRed:32/255.0 green:58/255.0 blue:52/255.0 alpha:0.95];
        btn.layer.borderColor = [UIColor colorWithRed:99/255.0 green:223/255.0 blue:182/255.0 alpha:0.35].CGColor;
        btn.tag = 1000 + (NSInteger)i;
        [btn addTarget:self action:@selector(customChipTapped:) forControlEvents:UIControlEventTouchUpInside];
        UILongPressGestureRecognizer *lp = [[UILongPressGestureRecognizer alloc] initWithTarget:self action:@selector(customChipLongPressed:)];
        lp.minimumPressDuration = 0.55;
        [btn addGestureRecognizer:lp];
        [_chipsStack addArrangedSubview:btn];
    }

    // "+" add custom shortcut button
    UIButton *addBtn = [self makeChipButtonWithTitle:@"＋" accent:YES];
    addBtn.accessibilityLabel = @"添加自定义快捷键";
    [addBtn addTarget:self action:@selector(openAddShortcutEditor) forControlEvents:UIControlEventTouchUpInside];
    [_chipsStack addArrangedSubview:addBtn];
}

- (void)layoutSubviews {
    [super layoutSubviews];
    UIEdgeInsets safe = self.safeAreaInsets;
    CGFloat w = CGRectGetWidth(self.bounds);
    CGFloat h = CGRectGetHeight(self.bounds);
    if (w <= 0 || h <= 0) return;

    CGFloat maxOffset = MAX(0, h - safe.top - safe.bottom - 90);
    _verticalOffset = MAX(0, MIN(maxOffset, _verticalOffset));

    CGFloat barH = 40;
    CGFloat sidePad = MAX(10, MAX(safe.left, safe.right) + 8);
    CGFloat barW = MIN(w - sidePad * 2, 760);
    CGFloat barX = (w - barW) * 0.5;
    CGFloat barY = h - safe.bottom - barH - 6 - _verticalOffset;
    _barContainer.frame = CGRectMake(barX, barY, barW, barH);

    _collapseInsideBtn.frame = CGRectMake(2, 0, 30, barH);
    _dragHandle.frame = CGRectMake(32, 0, 26, barH);
    _scrollView.frame = CGRectMake(58, 0, MAX(0, barW - 62), barH);

    CGFloat pillW = 76;
    CGFloat pillH = 26;
    _collapsePill.frame = CGRectMake((w - pillW) * 0.5, h - safe.bottom - pillH - 4, pillW, pillH);
}

- (UIView *)hitTest:(CGPoint)point withEvent:(UIEvent *)event {
    if (self.hidden || self.alpha < 0.01) return nil;
    if (_collapsed) {
        CGPoint p = [self convertPoint:point toView:_collapsePill];
        if (CGRectContainsPoint(_collapsePill.bounds, p)) {
            return [_collapsePill hitTest:p withEvent:event];
        }
        return nil;
    }
    CGPoint p = [self convertPoint:point toView:_barContainer];
    if (CGRectContainsPoint(_barContainer.bounds, p)) {
        return [_barContainer hitTest:p withEvent:event];
    }
    return nil;
}

- (CGFloat)occupiedBottomHeight {
    if (self.hidden || _collapsed) return 0;
    return 48 + _verticalOffset;
}

- (void)setCollapsed:(BOOL)collapsed animated:(BOOL)animated {
    if (_collapsed == collapsed) return;
    _collapsed = collapsed;
    [NSUserDefaults.standardUserDefaults setBool:collapsed forKey:PLShortcutBarCollapsedKey];
    [self updateCollapsedAppearanceAnimated:animated];
    if (self.onLayoutChanged) self.onLayoutChanged();
}

- (void)updateCollapsedAppearanceAnimated:(BOOL)animated {
    void (^apply)(void) = ^{
        self->_barContainer.hidden = self->_collapsed;
        self->_barContainer.alpha = self->_collapsed ? 0 : 1;
        self->_collapsePill.hidden = !self->_collapsed;
        self->_collapsePill.alpha = self->_collapsed ? 0.92 : 0;
    };
    if (animated) {
        _barContainer.hidden = NO;
        _collapsePill.hidden = NO;
        [UIView animateWithDuration:0.18 animations:apply completion:^(__unused BOOL finished) {
            self->_barContainer.hidden = self->_collapsed;
            self->_collapsePill.hidden = !self->_collapsed;
        }];
    } else {
        apply();
    }
}

- (void)collapseTapped {
    [self setCollapsed:YES animated:YES];
}

- (void)expandTapped {
    [self setCollapsed:NO animated:YES];
}

- (void)handleVerticalDrag:(UIPanGestureRecognizer *)pan {
    if (pan.state == UIGestureRecognizerStateBegan) {
        _dragStartOffset = _verticalOffset;
    } else if (pan.state == UIGestureRecognizerStateChanged) {
        CGPoint trans = [pan translationInView:self];
        UIEdgeInsets safe = self.safeAreaInsets;
        CGFloat maxOffset = MAX(0, CGRectGetHeight(self.bounds) - safe.top - safe.bottom - 90);
        _verticalOffset = MAX(0, MIN(maxOffset, _dragStartOffset - trans.y));
        [self setNeedsLayout];
        [self layoutIfNeeded];
    } else if (pan.state == UIGestureRecognizerStateEnded || pan.state == UIGestureRecognizerStateCancelled) {
        UIEdgeInsets safe = self.safeAreaInsets;
        CGFloat maxOffset = MAX(0, CGRectGetHeight(self.bounds) - safe.top - safe.bottom - 90);
        _verticalOffset = MAX(0, MIN(maxOffset, _verticalOffset));
        [NSUserDefaults.standardUserDefaults setDouble:(double)_verticalOffset forKey:PLShortcutBarOffsetYKey];
        if (self.onLayoutChanged) self.onLayoutChanged();
    }
}

- (void)modifierChipTapped:(UIButton *)sender {
    char mask = (char)sender.tag;
    _stickyModifiers ^= mask;
    [self updateModifierButtonStyles];
}

- (void)updateModifierButtonStyles {
    for (NSNumber *key in _modifierButtons) {
        char mask = (char)key.intValue;
        BOOL active = (_stickyModifiers & mask) != 0;
        UIButton *btn = _modifierButtons[key];
        btn.backgroundColor = active
            ? [UIColor colorWithRed:50/255.0 green:97/255.0 blue:231/255.0 alpha:0.95]
            : [UIColor colorWithRed:34/255.0 green:44/255.0 blue:62/255.0 alpha:0.95];
        btn.layer.borderColor = active
            ? [UIColor colorWithRed:110/255.0 green:156/255.0 blue:255/255.0 alpha:0.6].CGColor
            : [UIColor colorWithWhite:1 alpha:0.14].CGColor;
    }
}

- (void)releaseStickyModifiers {
    if (_stickyModifiers == 0) return;
    _stickyModifiers = 0;
    [self updateModifierButtonStyles];
}

- (void)fireItem:(PLShortcutChordItem *)item {
    if (!item) return;
    char mods = (char)(((item.modifiers & 1) ? PLModShift : 0) |
                       ((item.modifiers & 2) ? PLModCtrl  : 0) |
                       ((item.modifiers & 4) ? PLModAlt   : 0) |
                       ((item.modifiers & 8) ? PLModMeta  : 0));
    mods |= _stickyModifiers;
    if (self.onSendChord) {
        self.onSendChord((short)item.keyCode, mods);
    }
    if (_stickyModifiers != 0) {
        [self releaseStickyModifiers];
    }
}

- (void)builtInChipTapped:(UIButton *)sender {
    NSArray<PLShortcutChordItem *> *items = [self builtInItems];
    if (sender.tag >= 0 && sender.tag < (NSInteger)items.count) {
        [self fireItem:items[sender.tag]];
    }
}

- (void)customChipTapped:(UIButton *)sender {
    NSInteger idx = sender.tag - 1000;
    if (idx >= 0 && idx < (NSInteger)_customItems.count) {
        [self fireItem:_customItems[idx]];
    }
}

- (void)customChipLongPressed:(UILongPressGestureRecognizer *)lp {
    if (lp.state != UIGestureRecognizerStateBegan) return;
    NSInteger idx = lp.view.tag - 1000;
    if (idx < 0 || idx >= (NSInteger)_customItems.count) return;
    PLShortcutChordItem *item = _customItems[idx];
    UIViewController *vc = self.presenter;
    if (!vc) return;
    while (vc.presentedViewController && !vc.presentedViewController.isBeingDismissed) {
        vc = vc.presentedViewController;
    }
    UIAlertController *alert = [UIAlertController alertControllerWithTitle:@"删除自定义快捷键"
                                                                   message:[NSString stringWithFormat:@"确定删除「%@」吗？", item.label]
                                                            preferredStyle:UIAlertControllerStyleAlert];
    [alert addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:nil]];
    __weak typeof(self) weakSelf = self;
    [alert addAction:[UIAlertAction actionWithTitle:@"删除" style:UIAlertActionStyleDestructive handler:^(__unused UIAlertAction *action) {
        typeof(self) strongSelf = weakSelf;
        if (!strongSelf) return;
        if (idx >= 0 && idx < (NSInteger)strongSelf->_customItems.count) {
            [strongSelf->_customItems removeObjectAtIndex:(NSUInteger)idx];
            [strongSelf saveCustomItems];
            [strongSelf rebuildChips];
        }
    }]];
    [vc presentViewController:alert animated:YES completion:nil];
}

- (void)openAddShortcutEditor {
    UIViewController *vc = self.presenter;
    if (!vc) return;
    while (vc.presentedViewController && !vc.presentedViewController.isBeingDismissed) {
        vc = vc.presentedViewController;
    }
    PLShortcutBarAddController *editor = [PLShortcutBarAddController new];
    __weak typeof(self) weakSelf = self;
    editor.onCreated = ^(PLShortcutChordItem *item) {
        typeof(self) strongSelf = weakSelf;
        if (!strongSelf || !item) return;
        [strongSelf->_customItems addObject:item];
        [strongSelf saveCustomItems];
        [strongSelf rebuildChips];
    };
    UINavigationController *nav = [[UINavigationController alloc] initWithRootViewController:editor];
    nav.modalPresentationStyle = UIModalPresentationFormSheet;
    [vc presentViewController:nav animated:YES completion:nil];
}

@end
