#import "PLRightDock.h"
#import "PLAndroidTheme.h"

static NSString *const kPLRightDockPrefKey = @"piulink.rightDock.items";
static NSString *const kPLRightDockVisibleKey = @"PiuLink.RightDockVisible";
static const NSInteger kPLRightDockMaxItems = 12;

static BOOL PLRightDockIsChinese(void) {
    NSString *lang = NSLocale.preferredLanguages.firstObject ?: @"";
    return [lang hasPrefix:@"zh"];
}

static NSString *PLDockText(NSString *en, NSString *zh) {
    return PLRightDockIsChinese() ? zh : en;
}

static NSString *PLDockCompactLabel(PLRightDockItem *item) {
    if (item.label.length > 0) return item.label;
    if (item.type == PLRightDockItemTypeShortcut) {
        return [PLRightDockConfig formatChordWithKeyCode:item.keyCode modifiers:item.modifiers];
    }
    static NSDictionary<NSString *, NSArray<NSString *> *> *shortNames = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        shortNames = @{
            @"keyboard": @[@"Keys", @"键盘"],
            @"show_desktop": @[@"Desk", @"桌面"],
            @"screenshot": @[@"Snip", @"截屏"],
            @"print_screen": @[@"Shot", @"截图"],
            @"task_view": @[@"Tasks", @"任务"],
            @"window_next": @[@"Next", @"切窗"],
            @"window_previous": @[@"Prev", @"上窗"],
            @"close_window": @[@"Close", @"关闭"],
            @"task_manager": @[@"Mgr", @"任务"],
            @"stats": @[@"HUD", @"HUD"],
            @"game_look": @[@"3D", @"3D视角"],
            @"gyro_mouse": @[@"Gyro", @"陀螺仪"],
            @"virtual_wasd": @[@"WASD", @"WASD"],
            @"edit_wasd": @[@"Edit", @"编辑"],
            @"file_transfer": @[@"Files", @"传文件"],
            @"gestures": @[@"Help", @"手势"],
            @"menu": @[@"Menu", @"菜单"],
        };
    });
    NSArray<NSString *> *pair = shortNames[item.action];
    if (pair.count == 2) return PLDockText(pair[0], pair[1]);
    return [item displayLabel];
}

@implementation PLRightDockItem

+ (instancetype)functionItem:(NSString *)action {
    PLRightDockItem *item = [PLRightDockItem new];
    item.itemId = action ?: @"keyboard";
    item.type = PLRightDockItemTypeFunction;
    item.action = action ?: @"keyboard";
    item.keyCode = 0;
    item.modifiers = 0;
    item.icon = @"keyboard";
    item.label = @"";
    for (NSDictionary *spec in [PLRightDockConfig availableFunctions]) {
        if ([spec[@"id"] isEqualToString:item.action]) {
            item.icon = spec[@"icon"] ?: @"bolt.fill";
            break;
        }
    }
    return item;
}

+ (instancetype)shortcutItem:(NSInteger)keyCode modifiers:(NSInteger)modifiers icon:(NSString *)icon label:(NSString *)label {
    PLRightDockItem *item = [PLRightDockItem new];
    item.itemId = [NSUUID UUID].UUIDString;
    item.type = PLRightDockItemTypeShortcut;
    item.action = @"";
    item.keyCode = keyCode;
    item.modifiers = modifiers & 0x0F;
    item.icon = icon.length > 0 ? icon : @"bolt.fill";
    item.label = label ?: @"";
    return item;
}

- (instancetype)copyItem {
    PLRightDockItem *copy = [PLRightDockItem new];
    copy.itemId = self.itemId;
    copy.type = self.type;
    copy.action = self.action;
    copy.keyCode = self.keyCode;
    copy.modifiers = self.modifiers;
    copy.icon = self.icon;
    copy.label = self.label;
    return copy;
}

- (NSString *)displayLabel {
    if (self.label.length > 0) return self.label;
    if (self.type == PLRightDockItemTypeShortcut) {
        return [PLRightDockConfig formatChordWithKeyCode:self.keyCode modifiers:self.modifiers];
    }
    for (NSDictionary *spec in [PLRightDockConfig availableFunctions]) {
        if ([spec[@"id"] isEqualToString:self.action]) {
            return PLDockText(spec[@"en"], spec[@"zh"]);
        }
    }
    return self.action;
}

- (NSString *)subtitle {
    if (self.type == PLRightDockItemTypeShortcut) {
        NSString *prefix = PLDockText(@"Shortcut · ", @"快捷键 · ");
        return [prefix stringByAppendingString:[PLRightDockConfig formatChordWithKeyCode:self.keyCode modifiers:self.modifiers]];
    }
    for (NSDictionary *spec in [PLRightDockConfig availableFunctions]) {
        if ([spec[@"id"] isEqualToString:self.action]) {
            NSString *prefix = PLDockText(@"Action · ", @"功能键 · ");
            return [prefix stringByAppendingString:PLDockText(spec[@"subEn"], spec[@"subZh"])];
        }
    }
    return PLDockText(@"Action", @"功能键");
}

- (NSDictionary *)toDictionary {
    return @{
        @"id": self.itemId ?: @"",
        @"type": self.type == PLRightDockItemTypeShortcut ? @"shortcut" : @"function",
        @"action": self.action ?: @"",
        @"keyCode": @(self.keyCode),
        @"modifiers": @(self.modifiers & 0x0F),
        @"icon": self.icon ?: @"bolt.fill",
        @"label": self.label ?: @""
    };
}

+ (nullable instancetype)fromDictionary:(NSDictionary *)dict {
    if (![dict isKindOfClass:NSDictionary.class]) return nil;
    NSString *typeStr = dict[@"type"];
    if (![typeStr isKindOfClass:NSString.class]) return nil;
    PLRightDockItem *item = [PLRightDockItem new];
    item.itemId = [dict[@"id"] isKindOfClass:NSString.class] && ((NSString *)dict[@"id"]).length > 0
        ? dict[@"id"] : [NSUUID UUID].UUIDString;
    if ([typeStr isEqualToString:@"shortcut"]) {
        item.type = PLRightDockItemTypeShortcut;
        item.keyCode = [dict[@"keyCode"] integerValue];
        item.modifiers = [dict[@"modifiers"] integerValue] & 0x0F;
        item.action = @"";
        if (item.keyCode <= 0) return nil;
    } else if ([typeStr isEqualToString:@"function"]) {
        item.type = PLRightDockItemTypeFunction;
        item.action = [dict[@"action"] isKindOfClass:NSString.class] ? dict[@"action"] : @"";
        if (item.action.length == 0) return nil;
    } else {
        return nil;
    }
    item.icon = [dict[@"icon"] isKindOfClass:NSString.class] && ((NSString *)dict[@"icon"]).length > 0
        ? dict[@"icon"] : @"bolt.fill";
    item.label = [dict[@"label"] isKindOfClass:NSString.class] ? dict[@"label"] : @"";
    return item;
}

@end

@implementation PLRightDockConfig

+ (BOOL)isRightDockVisible {
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    return [defaults objectForKey:kPLRightDockVisibleKey] == nil ||
        [defaults boolForKey:kPLRightDockVisibleKey];
}

+ (void)setRightDockVisible:(BOOL)visible {
    [NSUserDefaults.standardUserDefaults setBool:visible forKey:kPLRightDockVisibleKey];
}

+ (NSArray<PLRightDockItem *> *)defaultItems {
    return @[[PLRightDockItem functionItem:@"keyboard"]];
}

+ (NSArray<PLRightDockItem *> *)loadItems {
    id stored = [NSUserDefaults.standardUserDefaults objectForKey:kPLRightDockPrefKey];
    if (!stored) {
        return [self defaultItems];
    }
    if (![stored isKindOfClass:NSArray.class]) {
        NSLog(@"PiuLink RightDock config corrupt (non-array); backing up and resetting to defaults.");
        [NSUserDefaults.standardUserDefaults setObject:stored forKey:@"piulink.stream.rightDockItems.corruptBackup"];
        [NSNotificationCenter.defaultCenter postNotificationName:@"PLRightDockConfigCorruptReset" object:nil];
        return [self defaultItems];
    }
    NSArray *raw = (NSArray *)stored;
    if (raw.count == 0) {
        return [self defaultItems];
    }
    NSMutableArray<PLRightDockItem *> *out = [NSMutableArray array];
    for (id entry in raw) {
        if (out.count >= kPLRightDockMaxItems) break;
        PLRightDockItem *item = [PLRightDockItem fromDictionary:entry];
        if (item) [out addObject:item];
    }
    if (out.count == 0) {
        NSLog(@"PiuLink RightDock config contained 0 valid items; backing up and resetting to defaults.");
        [NSUserDefaults.standardUserDefaults setObject:raw forKey:@"piulink.stream.rightDockItems.corruptBackup"];
        [NSNotificationCenter.defaultCenter postNotificationName:@"PLRightDockConfigCorruptReset" object:nil];
        return [self defaultItems];
    }
    return out;
}

+ (void)saveItems:(NSArray<PLRightDockItem *> *)items {
    NSMutableArray<NSDictionary *> *encoded = [NSMutableArray array];
    for (PLRightDockItem *item in items) {
        if (encoded.count >= kPLRightDockMaxItems) break;
        [encoded addObject:[item toDictionary]];
    }
    if (encoded.count == 0) {
        [NSUserDefaults.standardUserDefaults removeObjectForKey:kPLRightDockPrefKey];
    } else {
        [NSUserDefaults.standardUserDefaults setObject:encoded forKey:kPLRightDockPrefKey];
    }
}

+ (NSArray<NSDictionary<NSString *, NSString *> *> *)availableFunctions {
    static NSArray *fns = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        fns = @[
            @{@"id": @"keyboard", @"icon": @"keyboard", @"zh": @"屏幕键盘", @"en": @"On-screen keyboard", @"subZh": @"打开或收起键盘", @"subEn": @"Toggle keyboard"},
            @{@"id": @"show_desktop", @"icon": @"desktopcomputer", @"zh": @"显示桌面", @"en": @"Show desktop", @"subZh": @"Win+D", @"subEn": @"Win+D"},
            @{@"id": @"screenshot", @"icon": @"viewfinder", @"zh": @"区域截屏", @"en": @"Screenshot", @"subZh": @"Win+Shift+S", @"subEn": @"Win+Shift+S"},
            @{@"id": @"print_screen", @"icon": @"camera", @"zh": @"全屏截图", @"en": @"Print Screen", @"subZh": @"PrtSc", @"subEn": @"PrtSc"},
            @{@"id": @"task_view", @"icon": @"square.grid.2x2", @"zh": @"任务视图", @"en": @"Task view", @"subZh": @"Win+Tab", @"subEn": @"Win+Tab"},
            @{@"id": @"window_next", @"icon": @"arrow.left.arrow.right", @"zh": @"切换窗口", @"en": @"Switch window", @"subZh": @"Alt+Tab", @"subEn": @"Alt+Tab"},
            @{@"id": @"window_previous", @"icon": @"arrow.uturn.backward", @"zh": @"上一窗口", @"en": @"Previous window", @"subZh": @"Alt+Shift+Tab", @"subEn": @"Alt+Shift+Tab"},
            @{@"id": @"close_window", @"icon": @"xmark", @"zh": @"关闭窗口", @"en": @"Close window", @"subZh": @"Alt+F4", @"subEn": @"Alt+F4"},
            @{@"id": @"task_manager", @"icon": @"list.bullet", @"zh": @"任务管理器", @"en": @"Task Manager", @"subZh": @"Ctrl+Shift+Esc", @"subEn": @"Ctrl+Shift+Esc"},
            @{@"id": @"stats", @"icon": @"waveform.path.ecg", @"zh": @"性能统计", @"en": @"Performance stats", @"subZh": @"开关帧率面板", @"subEn": @"Toggle stats"},
            @{@"id": @"game_look", @"icon": @"scope", @"zh": @"游戏视角", @"en": @"Game Look", @"subZh": @"拖动旋转3D视角", @"subEn": @"Drag to turn 3D camera"},
            @{@"id": @"gyro_mouse", @"icon": @"gyroscope", @"zh": @"陀螺仪控鼠", @"en": @"Gyro Mouse", @"subZh": @"手机陀螺仪控制电脑鼠标", @"subEn": @"Control PC mouse with gyroscope"},
            @{@"id": @"virtual_wasd", @"icon": @"dpad", @"zh": @"虚拟WASD", @"en": @"Virtual WASD", @"subZh": @"开关虚拟方向盘", @"subEn": @"Toggle virtual WASD pad"},
            @{@"id": @"edit_wasd", @"icon": @"slider.horizontal.3", @"zh": @"编辑WASD", @"en": @"Edit WASD", @"subZh": @"调整位置大小与透明度", @"subEn": @"Drag position, size & opacity"},
            @{@"id": @"file_transfer", @"icon": @"folder.fill", @"zh": @"文件传输", @"en": @"File Transfer", @"subZh": @"上传或下载电脑文件", @"subEn": @"Upload & download files"},
            @{@"id": @"gestures", @"icon": @"hand.tap", @"zh": @"手势说明", @"en": @"Touch Gestures", @"subZh": @"查看触控与滚轮手势", @"subEn": @"View touch gesture guide"},
            @{@"id": @"menu", @"icon": @"line.3.horizontal", @"zh": @"串流菜单", @"en": @"Stream menu", @"subZh": @"打开左侧菜单", @"subEn": @"Open menu"},
        ];
    });
    return fns;
}

+ (NSArray<NSString *> *)availableIcons {
    return @[
        @"keyboard", @"desktopcomputer", @"viewfinder", @"camera", @"square.grid.2x2",
        @"arrow.left.arrow.right", @"arrow.uturn.backward", @"xmark", @"list.bullet", @"waveform.path.ecg",
        @"scope", @"dpad", @"slider.horizontal.3", @"gamecontroller.fill",
        @"mic.fill", @"cursorarrow", @"line.3.horizontal", @"pip.enter", @"bolt.fill",
        @"doc.on.doc", @"doc.on.clipboard", @"square.and.arrow.down", @"magnifyingglass", @"lock.fill",
        @"folder.fill", @"hand.tap"
    ];
}

+ (NSArray<NSDictionary<NSString *, id> *> *)shortcutPresets {
    return @[
        @{@"zh": @"复制", @"en": @"Copy", @"icon": @"doc.on.doc", @"vk": @(0x43), @"mods": @(2)},
        @{@"zh": @"粘贴", @"en": @"Paste", @"icon": @"doc.on.clipboard", @"vk": @(0x56), @"mods": @(2)},
        @{@"zh": @"撤销", @"en": @"Undo", @"icon": @"arrow.uturn.backward", @"vk": @(0x5A), @"mods": @(2)},
        @{@"zh": @"保存", @"en": @"Save", @"icon": @"square.and.arrow.down", @"vk": @(0x53), @"mods": @(2)},
        @{@"zh": @"全选", @"en": @"Select all", @"icon": @"square.grid.2x2", @"vk": @(0x41), @"mods": @(2)},
        @{@"zh": @"查找", @"en": @"Find", @"icon": @"magnifyingglass", @"vk": @(0x46), @"mods": @(2)},
        @{@"zh": @"关闭标签", @"en": @"Close tab", @"icon": @"xmark", @"vk": @(0x57), @"mods": @(2)},
        @{@"zh": @"资源管理器", @"en": @"Explorer", @"icon": @"desktopcomputer", @"vk": @(0x45), @"mods": @(8)},
        @{@"zh": @"锁屏", @"en": @"Lock PC", @"icon": @"lock.fill", @"vk": @(0x4C), @"mods": @(8)},
        @{@"zh": @"刷新", @"en": @"Refresh", @"icon": @"arrow.left.arrow.right", @"vk": @(0x74), @"mods": @(0)},
        @{@"zh": @"全屏", @"en": @"Fullscreen", @"icon": @"pip.enter", @"vk": @(0x7A), @"mods": @(0)},
        @{@"zh": @"Esc", @"en": @"Esc", @"icon": @"arrow.uturn.backward", @"vk": @(0x1B), @"mods": @(0)},
    ];
}

+ (NSArray<NSDictionary<NSString *, id> *> *)availableKeys {
    NSMutableArray *keys = [NSMutableArray array];
    for (int i = 0; i < 26; i++) {
        NSString *letter = [NSString stringWithFormat:@"%c", 'A' + i];
        [keys addObject:@{@"label": letter, @"vk": @(0x41 + i)}];
    }
    for (int i = 0; i < 10; i++) {
        NSString *digit = [NSString stringWithFormat:@"%d", i];
        [keys addObject:@{@"label": digit, @"vk": @(0x30 + i)}];
    }
    NSArray *special = @[
        @{@"label": @"Esc", @"vk": @(0x1B)},
        @{@"label": @"Tab", @"vk": @(0x09)},
        @{@"label": @"Enter", @"vk": @(0x0D)},
        @{@"label": @"Space", @"vk": @(0x20)},
        @{@"label": @"Backspace", @"vk": @(0x08)},
        @{@"label": @"Delete", @"vk": @(0x2E)},
        @{@"label": @"Insert", @"vk": @(0x2D)},
        @{@"label": @"Home", @"vk": @(0x24)},
        @{@"label": @"End", @"vk": @(0x23)},
        @{@"label": @"PgUp", @"vk": @(0x21)},
        @{@"label": @"PgDn", @"vk": @(0x22)},
        @{@"label": @"Up", @"vk": @(0x26)},
        @{@"label": @"Down", @"vk": @(0x28)},
        @{@"label": @"Left", @"vk": @(0x25)},
        @{@"label": @"Right", @"vk": @(0x27)},
        @{@"label": @"PrtSc", @"vk": @(0x2C)},
        @{@"label": @"F1", @"vk": @(0x70)}, @{@"label": @"F2", @"vk": @(0x71)},
        @{@"label": @"F3", @"vk": @(0x72)}, @{@"label": @"F4", @"vk": @(0x73)},
        @{@"label": @"F5", @"vk": @(0x74)}, @{@"label": @"F6", @"vk": @(0x75)},
        @{@"label": @"F7", @"vk": @(0x76)}, @{@"label": @"F8", @"vk": @(0x77)},
        @{@"label": @"F9", @"vk": @(0x78)}, @{@"label": @"F10", @"vk": @(0x79)},
        @{@"label": @"F11", @"vk": @(0x7A)}, @{@"label": @"F12", @"vk": @(0x7B)},
    ];
    [keys addObjectsFromArray:special];
    return keys;
}

+ (NSString *)formatChordWithKeyCode:(NSInteger)keyCode modifiers:(NSInteger)modifiers {
    NSMutableArray<NSString *> *parts = [NSMutableArray array];
    if (modifiers & 2) [parts addObject:@"Ctrl"];
    if (modifiers & 4) [parts addObject:@"Alt"];
    if (modifiers & 1) [parts addObject:@"Shift"];
    if (modifiers & 8) [parts addObject:@"Win"];
    NSString *keyLabel = [NSString stringWithFormat:@"0x%02lX", (long)keyCode];
    for (NSDictionary *entry in [self availableKeys]) {
        if ([entry[@"vk"] integerValue] == keyCode) {
            keyLabel = entry[@"label"];
            break;
        }
    }
    [parts addObject:keyLabel];
    return [parts componentsJoinedByString:@"+"];
}

@end

@interface PLRightDockView ()
@property (nonatomic, strong) UIVisualEffectView *glassView;
@property (nonatomic, strong) UIScrollView *scrollView;
@property (nonatomic, strong) NSLayoutConstraint *scrollMaxHeightConstraint;
@property (nonatomic, strong) UIStackView *stack;
@property (nonatomic, strong) NSArray<PLRightDockItem *> *items;
@property (nonatomic, strong) NSMutableSet<NSString *> *activeActions;
@end

@implementation PLRightDockView

- (instancetype)initWithFrame:(CGRect)frame {
    if (self = [super initWithFrame:frame]) {
        self.translatesAutoresizingMaskIntoConstraints = NO;
        self.backgroundColor = UIColor.clearColor;
        self.clipsToBounds = NO;
        self.layer.shadowColor = [UIColor colorWithRed:0.06 green:0.12 blue:0.28 alpha:1.0].CGColor;
        self.layer.shadowOpacity = 0.16;
        self.layer.shadowRadius = 16.0;
        self.layer.shadowOffset = CGSizeMake(0, 6);
        _activeActions = [NSMutableSet set];

        BOOL solid = PLMatteSolid();
        _glassView = [[UIVisualEffectView alloc] initWithEffect:solid ? nil :
            [UIBlurEffect effectWithStyle:UIBlurEffectStyleSystemChromeMaterial]];
        _glassView.translatesAutoresizingMaskIntoConstraints = NO;
        _glassView.layer.cornerRadius = 18;
        _glassView.layer.cornerCurve = kCACornerCurveContinuous;
        _glassView.layer.borderWidth = 1;
        _glassView.clipsToBounds = YES;
        _glassView.contentView.backgroundColor = solid ? PLClientSurface() : PLClientGlass();
        [self addSubview:_glassView];

        _scrollView = [[UIScrollView alloc] init];
        _scrollView.translatesAutoresizingMaskIntoConstraints = NO;
        _scrollView.showsVerticalScrollIndicator = NO;
        _scrollView.showsHorizontalScrollIndicator = NO;
        _scrollView.alwaysBounceVertical = NO;
        [_glassView.contentView addSubview:_scrollView];

        _stack = [[UIStackView alloc] init];
        _stack.translatesAutoresizingMaskIntoConstraints = NO;
        _stack.axis = UILayoutConstraintAxisVertical;
        _stack.alignment = UIStackViewAlignmentFill;
        _stack.spacing = 4;
        [_scrollView addSubview:_stack];

        NSLayoutConstraint *fitHeight = [_scrollView.heightAnchor constraintEqualToAnchor:_stack.heightAnchor];
        fitHeight.priority = UILayoutPriorityDefaultHigh;
        _scrollMaxHeightConstraint = [_scrollView.heightAnchor constraintLessThanOrEqualToConstant:320.0];

        [NSLayoutConstraint activateConstraints:@[
            [_glassView.topAnchor constraintEqualToAnchor:self.topAnchor],
            [_glassView.bottomAnchor constraintEqualToAnchor:self.bottomAnchor],
            [_glassView.leadingAnchor constraintEqualToAnchor:self.leadingAnchor],
            [_glassView.trailingAnchor constraintEqualToAnchor:self.trailingAnchor],
            [_scrollView.topAnchor constraintEqualToAnchor:_glassView.contentView.topAnchor constant:6],
            [_scrollView.bottomAnchor constraintEqualToAnchor:_glassView.contentView.bottomAnchor constant:-6],
            [_scrollView.leadingAnchor constraintEqualToAnchor:_glassView.contentView.leadingAnchor constant:5],
            [_scrollView.trailingAnchor constraintEqualToAnchor:_glassView.contentView.trailingAnchor constant:-5],
            [_scrollView.widthAnchor constraintEqualToAnchor:_stack.widthAnchor],
            [_stack.topAnchor constraintEqualToAnchor:_scrollView.contentLayoutGuide.topAnchor],
            [_stack.bottomAnchor constraintEqualToAnchor:_scrollView.contentLayoutGuide.bottomAnchor],
            [_stack.leadingAnchor constraintEqualToAnchor:_scrollView.contentLayoutGuide.leadingAnchor],
            [_stack.trailingAnchor constraintEqualToAnchor:_scrollView.contentLayoutGuide.trailingAnchor],
            fitHeight,
            _scrollMaxHeightConstraint,
        ]];

        [self updateGlassAppearance];
        [self reloadButtons];
    }
    return self;
}

- (void)layoutSubviews {
    [super layoutSubviews];
    UIView *container = self.superview;
    if (container) {
        CGFloat safeH = CGRectGetHeight(container.safeAreaLayoutGuide.layoutFrame);
        if (safeH > 80.0) {
            _scrollMaxHeightConstraint.constant = MAX(120.0, safeH - 36.0);
        }
    }
}

- (void)updateGlassAppearance {
    BOOL solid = PLMatteSolid();
    UIColor *border = solid ? PLClientBorder() : PLClientGlassBorder();
    _glassView.layer.borderColor = [border resolvedColorWithTraitCollection:self.traitCollection].CGColor;
    _glassView.contentView.backgroundColor = solid ? PLClientSurface() : PLClientGlass();
}

- (void)traitCollectionDidChange:(UITraitCollection *)previousTraitCollection {
    [super traitCollectionDidChange:previousTraitCollection];
    if ([self.traitCollection hasDifferentColorAppearanceComparedToTraitCollection:previousTraitCollection]) {
        [self updateGlassAppearance];
    }
}

- (void)applyVisualStateForButton:(UIButton *)button active:(BOOL)active {
    UIButtonConfiguration *cfg = button.configuration ? [button.configuration copy] : UIButtonConfiguration.plainButtonConfiguration;
    cfg.baseForegroundColor = active ? PLClientPrimaryInk() : PLClientInk();
    cfg.background.backgroundColor = active ? PLClientPrimaryFill() : UIColor.clearColor;
    button.configuration = cfg;
    button.selected = active;
}

- (void)reloadButtons {
    for (UIView *sub in self.stack.arrangedSubviews) {
        [self.stack removeArrangedSubview:sub];
        [sub removeFromSuperview];
    }
    self.items = [PLRightDockConfig loadItems];
    UIImageSymbolConfiguration *symCfg =
        [UIImageSymbolConfiguration configurationWithPointSize:16 weight:UIImageSymbolWeightMedium];
    for (NSUInteger i = 0; i < self.items.count; i++) {
        PLRightDockItem *item = self.items[i];
        UIButtonConfiguration *cfg = UIButtonConfiguration.plainButtonConfiguration;
        cfg.image = [UIImage systemImageNamed:item.icon withConfiguration:symCfg]
            ?: [UIImage systemImageNamed:@"bolt.fill" withConfiguration:symCfg];
        cfg.title = PLDockCompactLabel(item);
        cfg.imagePlacement = NSDirectionalRectEdgeTop;
        cfg.imagePadding = 3;
        cfg.titleLineBreakMode = NSLineBreakByTruncatingTail;
        cfg.contentInsets = NSDirectionalEdgeInsetsMake(6, 3, 5, 3);
        cfg.cornerStyle = UIButtonConfigurationCornerStyleFixed;
        cfg.background.cornerRadius = 12;
        cfg.titleTextAttributesTransformer = ^NSDictionary *(NSDictionary *incoming) {
            NSMutableDictionary *attrs = incoming.mutableCopy;
            attrs[NSFontAttributeName] = [UIFont systemFontOfSize:10 weight:UIFontWeightMedium];
            return attrs;
        };
        UIButton *button = [UIButton buttonWithConfiguration:cfg primaryAction:nil];
        button.tag = (NSInteger)i;
        button.translatesAutoresizingMaskIntoConstraints = NO;
        button.accessibilityLabel = [item displayLabel];
        BOOL isActive = (item.type == PLRightDockItemTypeFunction && [self.activeActions containsObject:item.action]);
        [self applyVisualStateForButton:button active:isActive];
        [button addTarget:self action:@selector(handleButtonTap:) forControlEvents:UIControlEventTouchUpInside];
        UILongPressGestureRecognizer *press = [[UILongPressGestureRecognizer alloc]
                                               initWithTarget:self action:@selector(handleLongPress:)];
        [button addGestureRecognizer:press];
        [NSLayoutConstraint activateConstraints:@[
            [button.widthAnchor constraintEqualToConstant:48],
            [button.heightAnchor constraintGreaterThanOrEqualToConstant:46],
        ]];
        [self.stack addArrangedSubview:button];
    }
}

- (void)setAction:(NSString *)action active:(BOOL)active {
    if (action.length == 0) return;
    if (active) {
        [self.activeActions addObject:action];
    } else {
        [self.activeActions removeObject:action];
    }
    for (UIView *sub in self.stack.arrangedSubviews) {
        if (![sub isKindOfClass:UIButton.class]) continue;
        NSInteger idx = sub.tag;
        if (idx < 0 || idx >= (NSInteger)self.items.count) continue;
        PLRightDockItem *item = self.items[(NSUInteger)idx];
        if (item.type == PLRightDockItemTypeFunction && [item.action isEqualToString:action]) {
            [self applyVisualStateForButton:(UIButton *)sub active:active];
        }
    }
}

- (void)handleButtonTap:(UIButton *)sender {
    NSInteger idx = sender.tag;
    if (idx < 0 || idx >= (NSInteger)self.items.count) return;
    if (self.onAction) self.onAction(self.items[(NSUInteger)idx]);
}

- (void)handleLongPress:(UILongPressGestureRecognizer *)gesture {
    if (gesture.state == UIGestureRecognizerStateBegan && self.onEditRequested) {
        self.onEditRequested();
    }
}

@end

@interface PLRightDockItemEditorController : UITableViewController
@property (nonatomic, strong) PLRightDockItem *draft;
@property (nonatomic, copy) void (^onCommit)(PLRightDockItem *item);
@end

@implementation PLRightDockItemEditorController

- (void)viewDidLoad {
    [super viewDidLoad];
    self.title = PLDockText(@"Edit Button", @"编辑右侧按钮");
    self.view.tintColor = PLClientAccent();
    self.tableView.backgroundColor = PLClientCanvas();
    self.tableView.separatorColor = PLClientBorder();
    self.navigationItem.rightBarButtonItem = [[UIBarButtonItem alloc]
        initWithBarButtonSystemItem:UIBarButtonSystemItemDone target:self action:@selector(doneTapped)];
}

- (void)doneTapped {
    if (self.onCommit) self.onCommit(self.draft);
    [self.navigationController popViewControllerAnimated:YES];
}

- (NSInteger)numberOfSectionsInTableView:(UITableView *)tableView {
    return 4;
}

- (NSString *)tableView:(UITableView *)tableView titleForHeaderInSection:(NSInteger)section {
    switch (section) {
        case 0: return PLDockText(@"Type", @"按钮类型");
        case 1: return self.draft.type == PLRightDockItemTypeFunction
            ? PLDockText(@"Action", @"选择功能")
            : PLDockText(@"Shortcut Presets", @"常用快捷键预设");
        case 2: return self.draft.type == PLRightDockItemTypeShortcut
            ? PLDockText(@"Modifiers & Key", @"修饰键与目标键")
            : PLDockText(@"Custom Label", @"自定义名称");
        default: return PLDockText(@"Icon / Logo", @"选择图标 / Logo");
    }
}

- (NSInteger)tableView:(UITableView *)tableView numberOfRowsInSection:(NSInteger)section {
    switch (section) {
        case 0: return 2;
        case 1: return self.draft.type == PLRightDockItemTypeFunction
            ? (NSInteger)[PLRightDockConfig availableFunctions].count
            : (NSInteger)[PLRightDockConfig shortcutPresets].count;
        case 2: return self.draft.type == PLRightDockItemTypeShortcut ? 6 : 1;
        default: return (NSInteger)[PLRightDockConfig availableIcons].count;
    }
}

- (UITableViewCell *)tableView:(UITableView *)tableView cellForRowAtIndexPath:(NSIndexPath *)indexPath {
    UITableViewCell *cell = [tableView dequeueReusableCellWithIdentifier:@"cell"];
    if (!cell) cell = [[UITableViewCell alloc] initWithStyle:UITableViewCellStyleSubtitle reuseIdentifier:@"cell"];
    cell.backgroundColor = PLClientSurface();
    cell.textLabel.textColor = PLClientInk();
    cell.detailTextLabel.textColor = PLClientMuted();
    cell.imageView.tintColor = PLClientAccent();
    cell.accessoryType = UITableViewCellAccessoryNone;
    cell.imageView.image = nil;
    cell.detailTextLabel.text = nil;

    if (indexPath.section == 0) {
        BOOL isFn = indexPath.row == 0;
        cell.textLabel.text = isFn ? PLDockText(@"Built-in Action", @"功能键") : PLDockText(@"Keyboard Shortcut", @"快捷键");
        cell.accessoryType = (self.draft.type == (isFn ? PLRightDockItemTypeFunction : PLRightDockItemTypeShortcut))
            ? UITableViewCellAccessoryCheckmark : UITableViewCellAccessoryNone;
    } else if (indexPath.section == 1 && self.draft.type == PLRightDockItemTypeFunction) {
        NSDictionary *spec = [PLRightDockConfig availableFunctions][(NSUInteger)indexPath.row];
        cell.textLabel.text = PLDockText(spec[@"en"], spec[@"zh"]);
        cell.detailTextLabel.text = PLDockText(spec[@"subEn"], spec[@"subZh"]);
        cell.imageView.image = [UIImage systemImageNamed:spec[@"icon"]];
        cell.accessoryType = [self.draft.action isEqualToString:spec[@"id"]]
            ? UITableViewCellAccessoryCheckmark : UITableViewCellAccessoryNone;
    } else if (indexPath.section == 1) {
        NSDictionary *preset = [PLRightDockConfig shortcutPresets][(NSUInteger)indexPath.row];
        cell.textLabel.text = PLDockText(preset[@"en"], preset[@"zh"]);
        cell.detailTextLabel.text = [PLRightDockConfig formatChordWithKeyCode:[preset[@"vk"] integerValue]
                                                                    modifiers:[preset[@"mods"] integerValue]];
        cell.imageView.image = [UIImage systemImageNamed:preset[@"icon"]];
    } else if (indexPath.section == 2 && self.draft.type == PLRightDockItemTypeShortcut) {
        if (indexPath.row < 4) {
            NSArray *names = @[@"Ctrl", @"Alt", @"Shift", @"Win"];
            NSInteger masks[4] = {2, 4, 1, 8};
            cell.textLabel.text = names[(NSUInteger)indexPath.row];
            cell.accessoryType = (self.draft.modifiers & masks[indexPath.row])
                ? UITableViewCellAccessoryCheckmark : UITableViewCellAccessoryNone;
        } else if (indexPath.row == 4) {
            cell.textLabel.text = PLDockText(@"Target Key", @"目标按键");
            cell.detailTextLabel.text = [PLRightDockConfig formatChordWithKeyCode:self.draft.keyCode modifiers:0];
            cell.accessoryType = UITableViewCellAccessoryDisclosureIndicator;
        } else {
            cell.textLabel.text = PLDockText(@"Custom Label", @"自定义名称");
            cell.detailTextLabel.text = self.draft.label.length > 0 ? self.draft.label : PLDockText(@"Auto", @"自动");
            cell.accessoryType = UITableViewCellAccessoryDisclosureIndicator;
        }
    } else if (indexPath.section == 2) {
        cell.textLabel.text = self.draft.label.length > 0 ? self.draft.label : PLDockText(@"Tap to set label", @"点击设置自定义名称");
        cell.accessoryType = UITableViewCellAccessoryDisclosureIndicator;
    } else {
        NSString *icon = [PLRightDockConfig availableIcons][(NSUInteger)indexPath.row];
        cell.textLabel.text = icon;
        cell.imageView.image = [UIImage systemImageNamed:icon];
        cell.accessoryType = [self.draft.icon isEqualToString:icon]
            ? UITableViewCellAccessoryCheckmark : UITableViewCellAccessoryNone;
    }
    return cell;
}

- (void)tableView:(UITableView *)tableView didSelectRowAtIndexPath:(NSIndexPath *)indexPath {
    [tableView deselectRowAtIndexPath:indexPath animated:YES];
    if (indexPath.section == 0) {
        self.draft.type = indexPath.row == 0 ? PLRightDockItemTypeFunction : PLRightDockItemTypeShortcut;
        if (self.draft.type == PLRightDockItemTypeFunction && self.draft.action.length == 0) {
            self.draft.action = @"show_desktop";
        } else if (self.draft.type == PLRightDockItemTypeShortcut && self.draft.keyCode <= 0) {
            self.draft.keyCode = 0x43;
            self.draft.modifiers = 2;
        }
        [tableView reloadData];
    } else if (indexPath.section == 1 && self.draft.type == PLRightDockItemTypeFunction) {
        NSDictionary *spec = [PLRightDockConfig availableFunctions][(NSUInteger)indexPath.row];
        self.draft.action = spec[@"id"];
        self.draft.icon = spec[@"icon"];
        self.draft.label = PLDockText(spec[@"en"], spec[@"zh"]);
        [tableView reloadData];
    } else if (indexPath.section == 1) {
        NSDictionary *preset = [PLRightDockConfig shortcutPresets][(NSUInteger)indexPath.row];
        self.draft.keyCode = [preset[@"vk"] integerValue];
        self.draft.modifiers = [preset[@"mods"] integerValue];
        self.draft.icon = preset[@"icon"];
        self.draft.label = PLDockText(preset[@"en"], preset[@"zh"]);
        [tableView reloadData];
    } else if (indexPath.section == 2 && self.draft.type == PLRightDockItemTypeShortcut) {
        if (indexPath.row < 4) {
            NSInteger masks[4] = {2, 4, 1, 8};
            self.draft.modifiers ^= masks[indexPath.row];
            [tableView reloadRowsAtIndexPaths:@[indexPath] withRowAnimation:UITableViewRowAnimationNone];
        } else if (indexPath.row == 4) {
            UIAlertController *sheet = [UIAlertController alertControllerWithTitle:PLDockText(@"Target Key", @"选择按键")
                                                                           message:nil
                                                                    preferredStyle:UIAlertControllerStyleActionSheet];
            for (NSDictionary *entry in [PLRightDockConfig availableKeys]) {
                [sheet addAction:[UIAlertAction actionWithTitle:entry[@"label"]
                                                          style:UIAlertActionStyleDefault
                                                        handler:^(UIAlertAction *a) {
                    self.draft.keyCode = [entry[@"vk"] integerValue];
                    [tableView reloadData];
                }]];
            }
            [sheet addAction:[UIAlertAction actionWithTitle:PLDockText(@"Cancel", @"取消") style:UIAlertActionStyleCancel handler:nil]];
            sheet.popoverPresentationController.sourceView = tableView;
            sheet.popoverPresentationController.sourceRect = [tableView rectForRowAtIndexPath:indexPath];
            [self presentViewController:sheet animated:YES completion:nil];
        } else {
            UIAlertController *prompt = [UIAlertController alertControllerWithTitle:PLDockText(@"Custom Label", @"自定义名称")
                                                                            message:nil
                                                                     preferredStyle:UIAlertControllerStyleAlert];
            [prompt addTextFieldWithConfigurationHandler:^(UITextField *tf) {
                tf.text = self.draft.label;
            }];
            [prompt addAction:[UIAlertAction actionWithTitle:PLDockText(@"Cancel", @"取消") style:UIAlertActionStyleCancel handler:nil]];
            [prompt addAction:[UIAlertAction actionWithTitle:PLDockText(@"OK", @"确定") style:UIAlertActionStyleDefault handler:^(UIAlertAction *a) {
                self.draft.label = prompt.textFields.firstObject.text ?: @"";
                [tableView reloadData];
            }]];
            [self presentViewController:prompt animated:YES completion:nil];
        }
    } else if (indexPath.section == 2) {
        UIAlertController *prompt = [UIAlertController alertControllerWithTitle:PLDockText(@"Custom Label", @"自定义名称")
                                                                        message:nil
                                                                 preferredStyle:UIAlertControllerStyleAlert];
        [prompt addTextFieldWithConfigurationHandler:^(UITextField *tf) {
            tf.text = self.draft.label;
        }];
        [prompt addAction:[UIAlertAction actionWithTitle:PLDockText(@"Cancel", @"取消") style:UIAlertActionStyleCancel handler:nil]];
        [prompt addAction:[UIAlertAction actionWithTitle:PLDockText(@"OK", @"确定") style:UIAlertActionStyleDefault handler:^(UIAlertAction *a) {
            self.draft.label = prompt.textFields.firstObject.text ?: @"";
            [tableView reloadData];
        }]];
        [self presentViewController:prompt animated:YES completion:nil];
    } else {
        self.draft.icon = [PLRightDockConfig availableIcons][(NSUInteger)indexPath.row];
        [tableView reloadSections:[NSIndexSet indexSetWithIndex:3] withRowAnimation:UITableViewRowAnimationNone];
    }
}

@end

@interface PLRightDockEditorViewController ()
@property (nonatomic, strong) NSMutableArray<PLRightDockItem *> *working;
@property (nonatomic, assign) BOOL dockVisibleDraft;
@end

@implementation PLRightDockEditorViewController

- (void)viewDidLoad {
    [super viewDidLoad];
    self.title = PLDockText(@"Right Dock Buttons", @"右侧按钮自定义");
    self.view.tintColor = PLClientAccent();
    self.tableView.backgroundColor = PLClientCanvas();
    self.tableView.separatorColor = PLClientBorder();
    self.dockVisibleDraft = [PLRightDockConfig isRightDockVisible];
    self.working = [NSMutableArray array];
    for (PLRightDockItem *it in [PLRightDockConfig loadItems]) {
        [self.working addObject:[it copyItem]];
    }
    self.editing = YES;
    self.tableView.allowsSelectionDuringEditing = YES;
    self.navigationItem.leftBarButtonItem = [[UIBarButtonItem alloc]
        initWithTitle:PLDockText(@"Cancel", @"取消") style:UIBarButtonItemStylePlain
               target:self action:@selector(cancelTapped)];
    self.navigationItem.rightBarButtonItem = [[UIBarButtonItem alloc]
        initWithBarButtonSystemItem:UIBarButtonSystemItemSave target:self action:@selector(saveTapped)];
}

- (void)cancelTapped {
    [self dismissViewControllerAnimated:YES completion:nil];
}

- (void)saveTapped {
    [PLRightDockConfig setRightDockVisible:self.dockVisibleDraft];
    [PLRightDockConfig saveItems:self.working];
    if (self.onSaved) self.onSaved();
    [self dismissViewControllerAnimated:YES completion:nil];
}

- (void)dockVisibleSwitchChanged:(UISwitch *)sender {
    self.dockVisibleDraft = sender.isOn;
}

- (NSInteger)numberOfSectionsInTableView:(UITableView *)tableView {
    return 3;
}

- (NSInteger)tableView:(UITableView *)tableView numberOfRowsInSection:(NSInteger)section {
    if (section == 0) return 1;
    if (section == 1) return (NSInteger)self.working.count;
    return 3;
}

- (UITableViewCell *)tableView:(UITableView *)tableView cellForRowAtIndexPath:(NSIndexPath *)indexPath {
    if (indexPath.section == 0) {
        UITableViewCell *cell = [tableView dequeueReusableCellWithIdentifier:@"dockToggleCell"];
        if (!cell) cell = [[UITableViewCell alloc] initWithStyle:UITableViewCellStyleDefault reuseIdentifier:@"dockToggleCell"];
        cell.backgroundColor = PLClientSurface();
        cell.textLabel.textColor = PLClientInk();
        cell.textLabel.numberOfLines = 0;
        cell.textLabel.text = PLDockText(@"Show right-side buttons (incl. keyboard)", @"显示右侧悬浮按钮（含屏幕键盘）");
        cell.selectionStyle = UITableViewCellSelectionStyleNone;
        UISwitch *sw = [UISwitch new];
        sw.onTintColor = PLClientAccent();
        sw.on = self.dockVisibleDraft;
        sw.accessibilityIdentifier = @"piulink.right-dock.visible-switch";
        [sw addTarget:self action:@selector(dockVisibleSwitchChanged:) forControlEvents:UIControlEventValueChanged];
        cell.accessoryView = sw;
        cell.editingAccessoryView = sw;
        return cell;
    }
    UITableViewCell *cell = [tableView dequeueReusableCellWithIdentifier:@"dockCell"];
    if (!cell) cell = [[UITableViewCell alloc] initWithStyle:UITableViewCellStyleSubtitle reuseIdentifier:@"dockCell"];
    cell.backgroundColor = PLClientSurface();
    cell.textLabel.textColor = indexPath.section == 2 && indexPath.row < 2 ? PLClientAccent() : PLClientInk();
    cell.detailTextLabel.textColor = PLClientMuted();
    cell.imageView.tintColor = PLClientAccent();
    cell.accessoryType = UITableViewCellAccessoryNone;
    cell.accessoryView = nil;
    cell.editingAccessoryView = nil;
    cell.detailTextLabel.text = nil;
    cell.imageView.image = nil;

    if (indexPath.section == 1) {
        PLRightDockItem *item = self.working[(NSUInteger)indexPath.row];
        cell.textLabel.text = [item displayLabel];
        cell.detailTextLabel.text = [item subtitle];
        cell.imageView.image = [UIImage systemImageNamed:item.icon];
        cell.accessoryType = UITableViewCellAccessoryDisclosureIndicator;
    } else if (indexPath.row == 0) {
        cell.textLabel.text = PLDockText(@"+ Add Action Button", @"+ 添加功能键");
    } else if (indexPath.row == 1) {
        cell.textLabel.text = PLDockText(@"+ Add Shortcut Button", @"+ 添加快捷键");
    } else {
        cell.textLabel.text = PLDockText(@"Reset to Default", @"恢复默认");
    }
    return cell;
}

- (BOOL)tableView:(UITableView *)tableView canEditRowAtIndexPath:(NSIndexPath *)indexPath {
    return indexPath.section == 1 && self.working.count > 1;
}

- (BOOL)tableView:(UITableView *)tableView canMoveRowAtIndexPath:(NSIndexPath *)indexPath {
    return indexPath.section == 1;
}

- (NSIndexPath *)tableView:(UITableView *)tableView targetIndexPathForMoveFromRowAtIndexPath:(NSIndexPath *)sourceIndexPath toProposedIndexPath:(NSIndexPath *)proposedDestinationIndexPath {
    if (proposedDestinationIndexPath.section != 1) {
        return [NSIndexPath indexPathForRow:(proposedDestinationIndexPath.section < 1 ? 0 : MAX(0, (NSInteger)self.working.count - 1)) inSection:1];
    }
    return proposedDestinationIndexPath;
}

- (void)tableView:(UITableView *)tableView moveRowAtIndexPath:(NSIndexPath *)src toIndexPath:(NSIndexPath *)dst {
    if (src.section != 1 || dst.section != 1) return;
    PLRightDockItem *item = self.working[(NSUInteger)src.row];
    [self.working removeObjectAtIndex:(NSUInteger)src.row];
    [self.working insertObject:item atIndex:(NSUInteger)dst.row];
}

- (void)tableView:(UITableView *)tableView commitEditingStyle:(UITableViewCellEditingStyle)style forRowAtIndexPath:(NSIndexPath *)indexPath {
    if (style == UITableViewCellEditingStyleDelete && indexPath.section == 1 && self.working.count > 1) {
        [self.working removeObjectAtIndex:(NSUInteger)indexPath.row];
        [tableView reloadData];
    }
}

- (void)tableView:(UITableView *)tableView didSelectRowAtIndexPath:(NSIndexPath *)indexPath {
    [tableView deselectRowAtIndexPath:indexPath animated:YES];
    if (indexPath.section == 0) {
        self.dockVisibleDraft = !self.dockVisibleDraft;
        [tableView reloadRowsAtIndexPaths:@[indexPath] withRowAnimation:UITableViewRowAnimationNone];
    } else if (indexPath.section == 1) {
        NSUInteger idx = (NSUInteger)indexPath.row;
        PLRightDockItemEditorController *editor = [[PLRightDockItemEditorController alloc] initWithStyle:UITableViewStyleInsetGrouped];
        editor.draft = [self.working[idx] copyItem];
        editor.onCommit = ^(PLRightDockItem *item) {
            self.working[idx] = item;
            [self.tableView reloadData];
        };
        [self.navigationController pushViewController:editor animated:YES];
    } else if (indexPath.row == 0 && self.working.count < kPLRightDockMaxItems) {
        PLRightDockItemEditorController *editor = [[PLRightDockItemEditorController alloc] initWithStyle:UITableViewStyleInsetGrouped];
        editor.draft = [PLRightDockItem functionItem:@"show_desktop"];
        editor.onCommit = ^(PLRightDockItem *item) {
            [self.working addObject:item];
            [self.tableView reloadData];
        };
        [self.navigationController pushViewController:editor animated:YES];
    } else if (indexPath.row == 1 && self.working.count < kPLRightDockMaxItems) {
        PLRightDockItemEditorController *editor = [[PLRightDockItemEditorController alloc] initWithStyle:UITableViewStyleInsetGrouped];
        editor.draft = [PLRightDockItem shortcutItem:0x43 modifiers:2 icon:@"doc.on.doc" label:PLDockText(@"Copy", @"复制")];
        editor.onCommit = ^(PLRightDockItem *item) {
            [self.working addObject:item];
            [self.tableView reloadData];
        };
        [self.navigationController pushViewController:editor animated:YES];
    } else if (indexPath.row == 2) {
        self.dockVisibleDraft = YES;
        self.working = [NSMutableArray arrayWithArray:[PLRightDockConfig defaultItems]];
        [tableView reloadData];
    }
}

@end
