#import "PLCustomButtons.h"
#import "PLGamepadLayout.h"
#import "PLRightDock.h"

static NSString *const PLCustomButtonsDefaultsKey = @"PiuLink.CustomScreenButtons.v1";
static NSString *const PLCustomButtonsVisibleKey = @"PiuLink.CustomScreenButtons.Visible.v1";
static NSString *const PLCameraLookPadDefaultsKey = @"PiuLink.CameraLookPad.v1";

static const int PLMouseButtonLeft   = 1;
static const int PLMouseButtonMiddle = 2;
static const int PLMouseButtonRight  = 3;

#pragma mark - PLCameraLookPadConfig

@implementation PLCameraLookPadConfig

+ (instancetype)defaultConfig {
    PLCameraLookPadConfig *cfg = [PLCameraLookPadConfig new];
    [cfg resetToDefaults];
    return cfg;
}

- (void)resetToDefaults {
    self.enabled = NO;
    self.mode = PLCameraLookPadModeFreeLook;
    self.sensitivity = 1.2;
    self.invertX = NO;
    self.invertY = NO;
    self.centerX = 0.75;
    self.centerY = 0.50;
    self.widthRatio = 0.48;
    self.heightRatio = 0.86;
    self.opacity = 0.18;
}

+ (instancetype)loadConfig {
    NSDictionary *dict = [NSUserDefaults.standardUserDefaults dictionaryForKey:PLCameraLookPadDefaultsKey];
    return [self fromDictionary:dict];
}

- (void)save {
    [NSUserDefaults.standardUserDefaults setObject:[self toDictionary] forKey:PLCameraLookPadDefaultsKey];
}

- (NSDictionary *)toDictionary {
    return @{
        @"enabled": @(self.enabled),
        @"mode": @(self.mode),
        @"sensitivity": @(self.sensitivity),
        @"invertX": @(self.invertX),
        @"invertY": @(self.invertY),
        @"centerX": @(self.centerX),
        @"centerY": @(self.centerY),
        @"widthRatio": @(self.widthRatio),
        @"heightRatio": @(self.heightRatio),
        @"opacity": @(self.opacity),
    };
}

+ (instancetype)fromDictionary:(nullable NSDictionary *)dict {
    PLCameraLookPadConfig *cfg = [self defaultConfig];
    if (![dict isKindOfClass:NSDictionary.class]) return cfg;
    if (dict[@"enabled"]) cfg.enabled = [dict[@"enabled"] boolValue];
    NSInteger m = [dict[@"mode"] integerValue];
    cfg.mode = (m >= PLCameraLookPadModeFreeLook && m <= PLCameraLookPadModeLeftDrag)
        ? (PLCameraLookPadMode)m : PLCameraLookPadModeFreeLook;
    if (dict[@"sensitivity"]) {
        cfg.sensitivity = MAX(0.3, MIN(3.0, [dict[@"sensitivity"] doubleValue]));
    }
    if (dict[@"invertX"]) cfg.invertX = [dict[@"invertX"] boolValue];
    if (dict[@"invertY"]) cfg.invertY = [dict[@"invertY"] boolValue];
    if (dict[@"centerX"]) cfg.centerX = MAX(0.05, MIN(0.95, [dict[@"centerX"] doubleValue]));
    if (dict[@"centerY"]) cfg.centerY = MAX(0.08, MIN(0.92, [dict[@"centerY"] doubleValue]));
    if (dict[@"widthRatio"]) cfg.widthRatio = MAX(0.20, MIN(1.00, [dict[@"widthRatio"] doubleValue]));
    if (dict[@"heightRatio"]) cfg.heightRatio = MAX(0.20, MIN(1.00, [dict[@"heightRatio"] doubleValue]));
    if (dict[@"opacity"]) cfg.opacity = MAX(0.0, MIN(1.0, [dict[@"opacity"] doubleValue]));
    return cfg;
}

+ (NSString *)labelForMode:(PLCameraLookPadMode)mode {
    switch (mode) {
        case PLCameraLookPadModeRightDrag: return @"右键旋转 (MMO)";
        case PLCameraLookPadModeLeftDrag:  return @"左键旋转";
        case PLCameraLookPadModeFreeLook:
        default:                           return @"自由视角 (FPS/TPS)";
    }
}

@end

#pragma mark - PLGameKeybindPreset

@implementation PLGameKeybindPreset

+ (PLCustomScreenButton *)btn:(NSString *)label vk:(NSInteger)vk x:(CGFloat)x y:(CGFloat)y size:(CGFloat)size {
    PLCustomScreenButton *b = [PLCustomScreenButton buttonWithLabel:label keyCode:vk modifiers:0];
    b.centerX = x;
    b.centerY = y;
    b.size = size;
    b.opacity = 0.78;
    return b;
}

+ (NSArray<PLGameKeybindPreset *> *)builtInPresets {
    NSMutableArray<PLGameKeybindPreset *> *list = [NSMutableArray array];

    // 1. 3D 通用 / FPS
    {
        PLGameKeybindPreset *p = [PLGameKeybindPreset new];
        p.presetId = @"builtin_3d_fps";
        p.name = @"3D 通用 / FPS（右半屏视角）";
        p.subtitle = @"右半屏自由转视角 · 开火/瞄准/跳跃/换弹/互动";
        p.lookMode = PLCameraLookPadModeFreeLook;
        p.lookSensitivity = 1.1;
        p.buttons = @[
            [self btn:@"疾跑" vk:0xA0 x:0.12 y:0.44 size:54],
            [self btn:@"下蹲" vk:0xA2 x:0.12 y:0.29 size:50],
            [self btn:@"背包" vk:0x09 x:0.20 y:0.15 size:48],
            [self btn:@"Esc" vk:0x1B x:0.11 y:0.15 size:46],
            [self btn:@"开火" vk:0x01 x:0.82 y:0.64 size:74],
            [self btn:@"瞄准" vk:0x02 x:0.71 y:0.74 size:62],
            [self btn:@"跳跃" vk:0x20 x:0.83 y:0.85 size:62],
            [self btn:@"换弹" vk:0x52 x:0.64 y:0.60 size:52],
            [self btn:@"互动" vk:0x45 x:0.73 y:0.46 size:52],
            [self btn:@"拾取" vk:0x46 x:0.83 y:0.44 size:52],
            [self btn:@"Q"   vk:0x51 x:0.63 y:0.42 size:50],
            [self btn:@"投掷" vk:0x47 x:0.60 y:0.82 size:48],
        ];
        [list addObject:p];
    }

    // 2. 原神 / 鸣潮 / 绝区零
    {
        PLGameKeybindPreset *p = [PLGameKeybindPreset new];
        p.presetId = @"builtin_3d_arpg";
        p.name = @"原神 / 鸣潮 / 绝区零";
        p.subtitle = @"右半屏自由转视角 · 普攻/闪避/E/Q/切人 1-4";
        p.lookMode = PLCameraLookPadModeFreeLook;
        p.lookSensitivity = 1.05;
        p.buttons = @[
            [self btn:@"菜单" vk:0x1B x:0.11 y:0.14 size:46],
            [self btn:@"地图" vk:0x4D x:0.19 y:0.14 size:46],
            [self btn:@"背包" vk:0x42 x:0.27 y:0.14 size:46],
            [self btn:@"光标" vk:0xA4 x:0.12 y:0.42 size:50],
            [self btn:@"1"    vk:0x31 x:0.84 y:0.20 size:44],
            [self btn:@"2"    vk:0x32 x:0.84 y:0.31 size:44],
            [self btn:@"3"    vk:0x33 x:0.84 y:0.42 size:44],
            [self btn:@"4"    vk:0x34 x:0.84 y:0.53 size:44],
            [self btn:@"普攻" vk:0x01 x:0.82 y:0.74 size:74],
            [self btn:@"闪避" vk:0x02 x:0.71 y:0.83 size:60],
            [self btn:@"跳跃" vk:0x20 x:0.83 y:0.89 size:56],
            [self btn:@"战技E" vk:0x45 x:0.72 y:0.64 size:56],
            [self btn:@"大招Q" vk:0x51 x:0.62 y:0.75 size:56],
            [self btn:@"拾取F" vk:0x46 x:0.64 y:0.52 size:52],
        ];
        [list addObject:p];
    }

    // 3. 黑神话：悟空 / 魂系动作
    {
        PLGameKeybindPreset *p = [PLGameKeybindPreset new];
        p.presetId = @"builtin_3d_souls";
        p.name = @"黑神话：悟空 / 魂系动作";
        p.subtitle = @"右半屏自由转视角 · 轻击/重击/翻滚/锁定/葫芦/法术";
        p.lookMode = PLCameraLookPadModeFreeLook;
        p.lookSensitivity = 1.1;
        p.buttons = @[
            [self btn:@"菜单" vk:0x1B x:0.11 y:0.14 size:46],
            [self btn:@"行囊" vk:0x42 x:0.20 y:0.14 size:46],
            [self btn:@"疾奔" vk:0xA0 x:0.12 y:0.44 size:54],
            [self btn:@"定身1" vk:0x31 x:0.39 y:0.88 size:48],
            [self btn:@"身法2" vk:0x32 x:0.47 y:0.88 size:48],
            [self btn:@"毫毛3" vk:0x33 x:0.55 y:0.88 size:48],
            [self btn:@"变身4" vk:0x34 x:0.63 y:0.88 size:48],
            [self btn:@"轻击" vk:0x01 x:0.82 y:0.70 size:74],
            [self btn:@"重击" vk:0x02 x:0.71 y:0.72 size:62],
            [self btn:@"翻滚" vk:0x20 x:0.83 y:0.88 size:62],
            [self btn:@"锁定" vk:0x04 x:0.83 y:0.46 size:54],
            [self btn:@"葫芦R" vk:0x52 x:0.73 y:0.52 size:54],
            [self btn:@"精魄F" vk:0x46 x:0.62 y:0.62 size:52],
        ];
        [list addObject:p];
    }

    // 4. 魔兽世界 / FF14 (MMO 右键视角)
    {
        PLGameKeybindPreset *p = [PLGameKeybindPreset new];
        p.presetId = @"builtin_3d_mmo";
        p.name = @"魔兽世界 / FF14（MMO 右键视角）";
        p.subtitle = @"右半屏自动按住右键转视角 · 技能栏 1-6 / Tab 切目标";
        p.lookMode = PLCameraLookPadModeRightDrag;
        p.lookSensitivity = 1.0;
        p.buttons = @[
            [self btn:@"Esc"  vk:0x1B x:0.11 y:0.14 size:46],
            [self btn:@"地图" vk:0x4D x:0.19 y:0.14 size:46],
            [self btn:@"背包" vk:0x42 x:0.27 y:0.14 size:46],
            [self btn:@"切目标" vk:0x09 x:0.12 y:0.44 size:54],
            [self btn:@"1"    vk:0x31 x:0.35 y:0.88 size:46],
            [self btn:@"2"    vk:0x32 x:0.43 y:0.88 size:46],
            [self btn:@"3"    vk:0x33 x:0.51 y:0.88 size:46],
            [self btn:@"4"    vk:0x34 x:0.59 y:0.88 size:46],
            [self btn:@"5"    vk:0x35 x:0.67 y:0.88 size:46],
            [self btn:@"6"    vk:0x36 x:0.75 y:0.88 size:46],
            [self btn:@"Q"    vk:0x51 x:0.65 y:0.68 size:52],
            [self btn:@"E"    vk:0x45 x:0.74 y:0.68 size:52],
            [self btn:@"R"    vk:0x52 x:0.74 y:0.52 size:52],
            [self btn:@"互动F" vk:0x46 x:0.83 y:0.52 size:52],
            [self btn:@"跳跃" vk:0x20 x:0.84 y:0.86 size:58],
            [self btn:@"左键" vk:0x01 x:0.84 y:0.69 size:56],
        ];
        [list addObject:p];
    }

    // 5. 三角洲 / PUBG / 瓦罗兰特
    {
        PLGameKeybindPreset *p = [PLGameKeybindPreset new];
        p.presetId = @"builtin_tactical_shooter";
        p.name = @"三角洲 / PUBG / 瓦罗兰特";
        p.subtitle = @"右半屏 1.25x 视角 · 左右双开火 / 开镜 / Q E 探头";
        p.lookMode = PLCameraLookPadModeFreeLook;
        p.lookSensitivity = 1.25;
        p.buttons = @[
            [self btn:@"左开火" vk:0x01 x:0.13 y:0.36 size:64],
            [self btn:@"冲刺" vk:0xA0 x:0.23 y:0.44 size:48],
            [self btn:@"背包" vk:0x09 x:0.16 y:0.14 size:46],
            [self btn:@"地图" vk:0x4D x:0.25 y:0.14 size:46],
            [self btn:@"开火" vk:0x01 x:0.82 y:0.64 size:72],
            [self btn:@"开镜" vk:0x02 x:0.83 y:0.42 size:60],
            [self btn:@"左探Q" vk:0x51 x:0.64 y:0.36 size:50],
            [self btn:@"右探E" vk:0x45 x:0.74 y:0.36 size:50],
            [self btn:@"换弹R" vk:0x52 x:0.71 y:0.58 size:52],
            [self btn:@"互动F" vk:0x46 x:0.61 y:0.54 size:50],
            [self btn:@"跳"   vk:0x20 x:0.84 y:0.85 size:56],
            [self btn:@"蹲C"  vk:0x43 x:0.75 y:0.86 size:48],
            [self btn:@"趴Z"  vk:0x5A x:0.66 y:0.86 size:46],
            [self btn:@"雷G"  vk:0x47 x:0.57 y:0.86 size:46],
        ];
        [list addObject:p];
    }

    // 6. 我的世界 / 沙盒建造
    {
        PLGameKeybindPreset *p = [PLGameKeybindPreset new];
        p.presetId = @"builtin_sandbox_mc";
        p.name = @"我的世界 / 沙盒建造";
        p.subtitle = @"右半屏自由转视角 · 挖掘/放置/跳跃/潜行/背包";
        p.lookMode = PLCameraLookPadModeFreeLook;
        p.lookSensitivity = 1.05;
        p.buttons = @[
            [self btn:@"菜单" vk:0x1B x:0.11 y:0.14 size:46],
            [self btn:@"潜行" vk:0xA0 x:0.12 y:0.44 size:54],
            [self btn:@"疾跑" vk:0xA2 x:0.21 y:0.44 size:50],
            [self btn:@"挖掘" vk:0x01 x:0.82 y:0.66 size:72],
            [self btn:@"放置" vk:0x02 x:0.71 y:0.74 size:62],
            [self btn:@"跳跃" vk:0x20 x:0.83 y:0.86 size:62],
            [self btn:@"背包E" vk:0x45 x:0.73 y:0.48 size:52],
            [self btn:@"丢弃Q" vk:0x51 x:0.63 y:0.48 size:50],
            [self btn:@"副手F" vk:0x46 x:0.83 y:0.46 size:50],
        ];
        [list addObject:p];
    }

    return [list copy];
}

@end

#pragma mark - UU-Style Right-Half 3D Camera Look Pad View

@interface PLCameraLookPadView : UIView
@property (nonatomic, strong) PLCameraLookPadConfig *config;
@property (nonatomic, assign) BOOL editing;
@property (nonatomic, copy, nullable) void (^onMouseMove)(short dx, short dy);
@property (nonatomic, copy, nullable) void (^onMouseButton)(int button, BOOL pressed);
@property (nonatomic, copy, nullable) void (^onConfigChanged)(void);
- (void)forceRelease;
- (void)syncAppearance;
@end

@implementation PLCameraLookPadView {
    UITouch *_activeTouch;
    CGPoint _lastTouchPoint;
    CGFloat _remainderX;
    CGFloat _remainderY;
    int _heldMouseButton;

    BOOL _resizingInEdit;
    CGPoint _dragStartTouch;
    CGPoint _dragStartCenter;
    CGSize _resizeStartRatio;

    UILabel *_editLabel;
    UIView *_resizeHandle;
}

- (instancetype)initWithConfig:(PLCameraLookPadConfig *)config {
    self = [super initWithFrame:CGRectZero];
    if (self) {
        _config = config;
        self.multipleTouchEnabled = YES;
        self.exclusiveTouch = NO;
        self.layer.cornerRadius = 14.0;

        _editLabel = [[UILabel alloc] initWithFrame:CGRectZero];
        _editLabel.textAlignment = NSTextAlignmentCenter;
        _editLabel.numberOfLines = 2;
        _editLabel.font = [UIFont systemFontOfSize:13 weight:UIFontWeightSemibold];
        _editLabel.textColor = [UIColor colorWithRed:224/255.0 green:242/255.0 blue:254/255.0 alpha:0.95];
        _editLabel.userInteractionEnabled = NO;
        [self addSubview:_editLabel];

        _resizeHandle = [[UIView alloc] initWithFrame:CGRectMake(0, 0, 22, 22)];
        _resizeHandle.backgroundColor = [UIColor colorWithRed:56/255.0 green:189/255.0 blue:248/255.0 alpha:0.95];
        _resizeHandle.layer.cornerRadius = 11.0;
        _resizeHandle.userInteractionEnabled = NO;
        [self addSubview:_resizeHandle];

        [self syncAppearance];
    }
    return self;
}

- (void)layoutSubviews {
    [super layoutSubviews];
    _editLabel.frame = CGRectInset(self.bounds, 10, 10);
    _resizeHandle.frame = CGRectMake(CGRectGetWidth(self.bounds) - 26, CGRectGetHeight(self.bounds) - 26, 22, 22);
}

- (void)syncAppearance {
    if (_editing) {
        self.backgroundColor = [UIColor colorWithRed:56/255.0 green:189/255.0 blue:248/255.0 alpha:0.20];
        self.layer.borderWidth = 2.0;
        self.layer.borderColor = [UIColor colorWithRed:56/255.0 green:189/255.0 blue:248/255.0 alpha:0.92].CGColor;
        _editLabel.hidden = NO;
        _resizeHandle.hidden = NO;
        _editLabel.text = [NSString stringWithFormat:@"3D 视角区域\n%@ · %.1fx",
                           [PLCameraLookPadConfig labelForMode:_config.mode], _config.sensitivity];
    } else {
        self.backgroundColor = UIColor.clearColor;
        self.layer.borderWidth = 1.0;
        self.layer.borderColor = [UIColor colorWithWhite:1.0 alpha:MAX(0.0, MIN(0.30, _config.opacity))].CGColor;
        _editLabel.hidden = YES;
        _resizeHandle.hidden = YES;
    }
}

- (void)forceRelease {
    if (_heldMouseButton != 0) {
        int btn = _heldMouseButton;
        _heldMouseButton = 0;
        if (self.onMouseButton) self.onMouseButton(btn, NO);
    }
    _activeTouch = nil;
    _remainderX = 0;
    _remainderY = 0;
}

- (void)touchesBegan:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    UITouch *touch = touches.anyObject;
    if (!touch) return;
    if (_editing) {
        _activeTouch = touch;
        _dragStartTouch = [touch locationInView:self.superview];
        _dragStartCenter = self.center;
        _resizeStartRatio = CGSizeMake(_config.widthRatio, _config.heightRatio);
        CGPoint local = [touch locationInView:self];
        _resizingInEdit = (local.x >= CGRectGetWidth(self.bounds) - 44 &&
                           local.y >= CGRectGetHeight(self.bounds) - 44);
        return;
    }
    if (_activeTouch != nil) return;
    _activeTouch = touch;
    _lastTouchPoint = [touch locationInView:self];
    _remainderX = 0;
    _remainderY = 0;
    if (_config.mode == PLCameraLookPadModeRightDrag) {
        _heldMouseButton = PLMouseButtonRight;
        if (self.onMouseButton) self.onMouseButton(_heldMouseButton, YES);
    } else if (_config.mode == PLCameraLookPadModeLeftDrag) {
        _heldMouseButton = PLMouseButtonLeft;
        if (self.onMouseButton) self.onMouseButton(_heldMouseButton, YES);
    }
}

- (void)touchesMoved:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    if (!_activeTouch || ![touches containsObject:_activeTouch]) return;
    if (_editing) {
        UIView *parent = self.superview;
        CGFloat pw = CGRectGetWidth(parent.bounds);
        CGFloat ph = CGRectGetHeight(parent.bounds);
        if (pw <= 0 || ph <= 0) return;
        CGPoint cur = [_activeTouch locationInView:parent];
        CGFloat dx = cur.x - _dragStartTouch.x;
        CGFloat dy = cur.y - _dragStartTouch.y;
        if (_resizingInEdit) {
            _config.widthRatio = MAX(0.20, MIN(1.00, _resizeStartRatio.width + dx / pw));
            _config.heightRatio = MAX(0.20, MIN(1.00, _resizeStartRatio.height + dy / ph));
        } else {
            CGFloat cx = MAX(0.05 * pw, MIN(0.95 * pw, _dragStartCenter.x + dx));
            CGFloat cy = MAX(0.08 * ph, MIN(0.92 * ph, _dragStartCenter.y + dy));
            _config.centerX = cx / pw;
            _config.centerY = cy / ph;
        }
        if (self.onConfigChanged) self.onConfigChanged();
        return;
    }
    CGPoint pt = [_activeTouch locationInView:self];
    CGFloat sens = MAX(0.3, MIN(3.0, _config.sensitivity));
    CGFloat dx = (pt.x - _lastTouchPoint.x) * sens;
    CGFloat dy = (pt.y - _lastTouchPoint.y) * sens;
    if (_config.invertX) dx = -dx;
    if (_config.invertY) dy = -dy;
    _lastTouchPoint = pt;
    _remainderX += dx;
    _remainderY += dy;
    short sendX = (short)MAX(-32000, MIN(32000, llround(_remainderX)));
    short sendY = (short)MAX(-32000, MIN(32000, llround(_remainderY)));
    _remainderX -= sendX;
    _remainderY -= sendY;
    if ((sendX != 0 || sendY != 0) && self.onMouseMove) {
        self.onMouseMove(sendX, sendY);
    }
}

- (void)touchesEnded:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    if (_activeTouch && [touches containsObject:_activeTouch]) {
        if (_editing) {
            _activeTouch = nil;
            _resizingInEdit = NO;
            [_config save];
        } else {
            [self forceRelease];
        }
    }
}

- (void)touchesCancelled:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    if (_activeTouch && [touches containsObject:_activeTouch]) {
        if (_editing) {
            _activeTouch = nil;
            _resizingInEdit = NO;
        } else {
            [self forceRelease];
        }
    }
}

@end

static const char PLCBModShift = 0x01;
static const char PLCBModCtrl  = 0x02;
static const char PLCBModAlt   = 0x04;
static const char PLCBModMeta  = 0x08;

static const struct { char mask; short vk; } kPLCBModTable[4] = {
    { PLCBModShift, 0xA0 },
    { PLCBModCtrl,  0xA2 },
    { PLCBModAlt,   0xA4 },
    { PLCBModMeta,  0x5B },
};

@implementation PLCustomScreenButton

+ (instancetype)buttonWithLabel:(NSString *)label keyCode:(NSInteger)keyCode modifiers:(NSInteger)modifiers {
    PLCustomScreenButton *btn = [PLCustomScreenButton new];
    btn.buttonId = NSUUID.UUID.UUIDString;
    btn.label = label.length ? label : [PLRightDockConfig formatChordWithKeyCode:keyCode modifiers:modifiers];
    btn.keyCode = keyCode;
    btn.modifiers = modifiers;
    btn.centerX = 0.80;
    btn.centerY = 0.65;
    btn.size = 62;
    btn.opacity = 0.78;
    return btn;
}

- (NSDictionary *)toDictionary {
    return @{
        @"id": self.buttonId ?: NSUUID.UUID.UUIDString,
        @"label": self.label ?: @"",
        @"keyCode": @(self.keyCode),
        @"modifiers": @(self.modifiers),
        @"centerX": @(self.centerX),
        @"centerY": @(self.centerY),
        @"size": @(self.size),
        @"opacity": @(self.opacity),
    };
}

+ (nullable instancetype)fromDictionary:(NSDictionary *)dict {
    if (![dict isKindOfClass:NSDictionary.class]) return nil;
    if (![dict[@"keyCode"] isKindOfClass:NSNumber.class]) return nil;
    NSInteger keyCode = [dict[@"keyCode"] integerValue];
    if (keyCode <= 0) return nil;
    PLCustomScreenButton *btn = [PLCustomScreenButton new];
    btn.buttonId = [dict[@"id"] isKindOfClass:NSString.class] ? dict[@"id"] : NSUUID.UUID.UUIDString;
    btn.keyCode = keyCode;
    btn.modifiers = [dict[@"modifiers"] integerValue];
    NSString *lbl = [dict[@"label"] isKindOfClass:NSString.class] ? dict[@"label"] : nil;
    btn.label = lbl.length ? lbl : [PLRightDockConfig formatChordWithKeyCode:keyCode modifiers:btn.modifiers];
    btn.centerX = MAX(0.05, MIN(0.95, [dict[@"centerX"] doubleValue] ?: 0.80));
    btn.centerY = MAX(0.08, MIN(0.92, [dict[@"centerY"] doubleValue] ?: 0.65));
    btn.size = MAX(44, MIN(120, [dict[@"size"] doubleValue] ?: 62));
    btn.opacity = MAX(0.25, MIN(1.0, [dict[@"opacity"] doubleValue] ?: 0.78));
    return btn;
}

@end

#pragma mark - Individual Floating Key Pad View

@interface PLCustomButtonPadView : UIView
@property (nonatomic, strong) PLCustomScreenButton *model;
@property (nonatomic, assign) BOOL editing;
@property (nonatomic, assign) BOOL selectedForEdit;
@property (nonatomic, assign, readonly) BOOL pressed;
@property (nonatomic, copy, nullable) void (^onPressStateChanged)(PLCustomButtonPadView *pad, BOOL pressed);
@property (nonatomic, copy, nullable) void (^onSelectedForEdit)(PLCustomButtonPadView *pad);
@property (nonatomic, copy, nullable) void (^onDragged)(PLCustomButtonPadView *pad, CGPoint newCenter);
@end

@implementation PLCustomButtonPadView {
    UILabel *_titleLabel;
    UITouch *_activeTouch;
    CGPoint _dragStartTouch;
    CGPoint _dragStartCenter;
}

- (instancetype)initWithModel:(PLCustomScreenButton *)model {
    self = [super initWithFrame:CGRectMake(0, 0, model.size, model.size)];
    if (self) {
        _model = model;
        self.multipleTouchEnabled = YES;
        self.exclusiveTouch = NO;
        self.isAccessibilityElement = YES;
        self.accessibilityTraits = UIAccessibilityTraitButton;
        self.layer.borderWidth = 1.75;
        self.layer.shadowColor = UIColor.blackColor.CGColor;
        self.layer.shadowOpacity = 0.55;
        self.layer.shadowRadius = 4.0;
        self.layer.shadowOffset = CGSizeMake(0, 1.5);

        _titleLabel = [[UILabel alloc] initWithFrame:self.bounds];
        _titleLabel.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
        _titleLabel.textAlignment = NSTextAlignmentCenter;
        _titleLabel.numberOfLines = 2;
        _titleLabel.adjustsFontSizeToFitWidth = YES;
        _titleLabel.minimumScaleFactor = 0.55;
        _titleLabel.font = [UIFont systemFontOfSize:13 weight:UIFontWeightBold];
        _titleLabel.textColor = UIColor.whiteColor;
        _titleLabel.shadowColor = [UIColor colorWithWhite:0.0 alpha:0.75];
        _titleLabel.shadowOffset = CGSizeMake(0, 1);
        _titleLabel.userInteractionEnabled = NO;
        [self addSubview:_titleLabel];

        [self syncAppearance];
    }
    return self;
}

- (void)syncAppearance {
    _titleLabel.text = _model.label;
    self.accessibilityLabel = _model.label.length > 0 ? _model.label : @"Custom Button";
    self.layer.cornerRadius = MIN(CGRectGetWidth(self.bounds), CGRectGetHeight(self.bounds)) * 0.5;
    self.alpha = _editing ? MAX(0.85, _model.opacity) : _model.opacity;
    if (_editing && _selectedForEdit) {
        self.backgroundColor = [UIColor colorWithRed:50/255.0 green:97/255.0 blue:231/255.0 alpha:0.88];
        self.layer.borderColor = [UIColor colorWithRed:150/255.0 green:190/255.0 blue:255/255.0 alpha:1.0].CGColor;
    } else if (_pressed) {
        self.backgroundColor = [UIColor colorWithRed:50/255.0 green:97/255.0 blue:231/255.0 alpha:0.90];
        self.layer.borderColor = [UIColor colorWithWhite:1 alpha:0.85].CGColor;
    } else {
        self.backgroundColor = [UIColor colorWithRed:20/255.0 green:26/255.0 blue:38/255.0 alpha:0.84];
        self.layer.borderColor = _editing
            ? [UIColor colorWithRed:99/255.0 green:223/255.0 blue:182/255.0 alpha:0.9].CGColor
            : [UIColor colorWithWhite:1 alpha:0.55].CGColor;
    }
}

- (void)layoutSubviews {
    [super layoutSubviews];
    self.layer.cornerRadius = MIN(CGRectGetWidth(self.bounds), CGRectGetHeight(self.bounds)) * 0.5;
}

- (void)forceRelease {
    _activeTouch = nil;
    if (_pressed) {
        _pressed = NO;
        [self syncAppearance];
        if (self.onPressStateChanged) self.onPressStateChanged(self, NO);
    }
}

- (void)touchesBegan:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    UITouch *t = touches.anyObject;
    if (!t) return;
    if (_editing) {
        _activeTouch = t;
        _dragStartTouch = [t locationInView:self.superview];
        _dragStartCenter = self.center;
        if (self.onSelectedForEdit) self.onSelectedForEdit(self);
        return;
    }
    if (!_activeTouch) {
        _activeTouch = t;
        _pressed = YES;
        [self syncAppearance];
        if (self.onPressStateChanged) self.onPressStateChanged(self, YES);
    }
}

- (void)touchesMoved:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    if (!_editing || !_activeTouch || ![touches containsObject:_activeTouch]) return;
    CGPoint cur = [_activeTouch locationInView:self.superview];
    CGPoint next = CGPointMake(_dragStartCenter.x + (cur.x - _dragStartTouch.x),
                               _dragStartCenter.y + (cur.y - _dragStartTouch.y));
    if (self.onDragged) self.onDragged(self, next);
}

- (void)touchesEnded:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    if (_activeTouch && [touches containsObject:_activeTouch]) {
        _activeTouch = nil;
        if (!_editing && _pressed) {
            _pressed = NO;
            [self syncAppearance];
            if (self.onPressStateChanged) self.onPressStateChanged(self, NO);
        }
    }
}

- (void)touchesCancelled:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    [self touchesEnded:touches withEvent:event];
}

@end

#pragma mark - Add / Edit Button Modal

@interface PLCustomButtonEditorController : UITableViewController
@property (nonatomic, strong, nullable) PLCustomScreenButton *editingButton;
@property (nonatomic, copy, nullable) void (^onSaved)(PLCustomScreenButton *button);
@end

@implementation PLCustomButtonEditorController {
    UITextField *_labelField;
    NSInteger _selectedModifiers;
    NSInteger _selectedKeyIndex;
    NSArray<NSDictionary<NSString *, id> *> *_keys;
}

- (instancetype)initWithButton:(nullable PLCustomScreenButton *)button {
    self = [super initWithStyle:UITableViewStyleInsetGrouped];
    if (self) {
        _editingButton = button;
        NSMutableArray *choices = [[PLRightDockConfig availableKeys] mutableCopy];
        for (NSDictionary *choice in @[
            @{@"label": @"鼠标左键", @"vk": @0x01}, @{@"label": @"鼠标右键", @"vk": @0x02},
            @{@"label": @"鼠标中键", @"vk": @0x04}, @{@"label": @"LShift", @"vk": @0xA0},
            @{@"label": @"LCtrl", @"vk": @0xA2}, @{@"label": @"LAlt", @"vk": @0xA4},
            @{@"label": @"LWin", @"vk": @0x5B},
        ]) {
            if (![[choices valueForKey:@"vk"] containsObject:choice[@"vk"]]) [choices addObject:choice];
        }
        if (button && ![[choices valueForKey:@"vk"] containsObject:@(button.keyCode)]) {
            [choices addObject:@{@"label": [NSString stringWithFormat:@"VK 0x%02lX", (long)button.keyCode],
                                 @"vk": @(button.keyCode)}];
        }
        _keys = [choices copy];
        _selectedModifiers = button ? button.modifiers : 0;
        _selectedKeyIndex = 0;
        if (button) {
            for (NSUInteger i = 0; i < _keys.count; i++) {
                if ([_keys[i][@"vk"] integerValue] == button.keyCode) {
                    _selectedKeyIndex = (NSInteger)i;
                    break;
                }
            }
        }
    }
    return self;
}

- (void)viewDidLoad {
    [super viewDidLoad];
    self.title = _editingButton ? @"编辑屏幕按键" : @"添加屏幕按键";
    self.navigationItem.leftBarButtonItem = [[UIBarButtonItem alloc] initWithTitle:@"取消"
                                                                             style:UIBarButtonItemStylePlain
                                                                            target:self
                                                                            action:@selector(cancelTapped)];
    self.navigationItem.rightBarButtonItem = [[UIBarButtonItem alloc] initWithTitle:@"保存"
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
    PLCustomScreenButton *btn = _editingButton ?: [PLCustomScreenButton buttonWithLabel:label keyCode:vk modifiers:_selectedModifiers];
    btn.keyCode = vk;
    btn.modifiers = _selectedModifiers;
    btn.label = label.length ? label : [PLRightDockConfig formatChordWithKeyCode:vk modifiers:_selectedModifiers];
    if (self.onSaved) self.onSaved(btn);
    [self dismissViewControllerAnimated:YES completion:nil];
}

- (NSInteger)numberOfSectionsInTableView:(UITableView *)tableView { return 3; }

- (NSString *)tableView:(UITableView *)tableView titleForHeaderInSection:(NSInteger)section {
    if (section == 0) return @"按键文字（可选）";
    if (section == 1) return @"修饰键（可选，用于组合键）";
    return @"绑定按键";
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
            _labelField.placeholder = @"如：跳跃 / 互动 / 背包（留空自动生成）";
            _labelField.text = _editingButton.label;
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
    UITableViewCell *cell = [tableView dequeueReusableCellWithIdentifier:@"cbOpt"];
    if (!cell) cell = [[UITableViewCell alloc] initWithStyle:UITableViewCellStyleDefault reuseIdentifier:@"cbOpt"];
    if (indexPath.section == 1) {
        NSArray<NSString *> *names = @[@"Ctrl", @"Alt", @"Shift", @"Win"];
        NSInteger masks[4] = { 2, 4, 1, 8 };
        cell.textLabel.text = names[indexPath.row];
        cell.accessoryType = (_selectedModifiers & masks[indexPath.row]) ? UITableViewCellAccessoryCheckmark : UITableViewCellAccessoryNone;
    } else {
        cell.textLabel.text = _keys[indexPath.row][@"label"];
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
        if (old != _selectedKeyIndex) [paths addObject:[NSIndexPath indexPathForRow:old inSection:2]];
        [tableView reloadRowsAtIndexPaths:paths withRowAnimation:UITableViewRowAnimationNone];
    }
}

@end

#pragma mark - PLCustomButtonsOverlayView

@implementation PLCustomButtonsOverlayView {
    NSMutableArray<PLCustomScreenButton *> *_models;
    NSMutableArray<PLCustomButtonPadView *> *_pads;
    NSMutableDictionary<NSString *, NSMutableSet<NSValue *> *> *_activeHoldersByKey;
    NSMutableDictionary<NSNumber *, NSMutableSet<NSValue *> *> *_mouseHolders;
    NSMutableDictionary<NSNumber *, NSMutableSet<NSValue *> *> *_activeHoldersByVK;
    NSMutableDictionary<NSNumber *, NSMutableSet<NSValue *> *> *_activeHoldersByModBit;
    PLCameraLookPadConfig *_cameraLookConfig;
    PLCameraLookPadView *_cameraLookPad;
    UIView *_editToolbar;
    UISlider *_sizeSlider;
    UISlider *_opacitySlider;
    UIButton *_editBtn;
    UIButton *_deleteBtn;
    __weak PLCustomButtonPadView *_selectedPad;
    BOOL _editing;
}

- (PLCameraLookPadConfig *)cameraLookConfig {
    return _cameraLookConfig;
}

- (BOOL)hasActiveOverlayContent {
    return _editing || (_buttonsVisible && (_models.count > 0 || _cameraLookConfig.enabled));
}

- (instancetype)initWithFrame:(CGRect)frame {
    self = [super initWithFrame:frame];
    if (self) {
        self.backgroundColor = UIColor.clearColor;
        self.multipleTouchEnabled = YES;
        self.exclusiveTouch = NO;
        _pads = [NSMutableArray array];
        _activeHoldersByKey = [NSMutableDictionary dictionary];
        _mouseHolders = [NSMutableDictionary dictionary];
        _activeHoldersByVK = [NSMutableDictionary dictionary];
        _activeHoldersByModBit = [NSMutableDictionary dictionary];
        _models = [self loadModels];
        _cameraLookConfig = [PLCameraLookPadConfig loadConfig];
        NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
        _buttonsVisible = [defaults objectForKey:PLCustomButtonsVisibleKey] == nil ? YES : [defaults boolForKey:PLCustomButtonsVisibleKey];
        [self buildCameraLookPad];
        [self buildEditToolbar];
        [self rebuildPads];

        NSNotificationCenter *nc = NSNotificationCenter.defaultCenter;
        [nc addObserver:self selector:@selector(handleAppWillDeactivate:) name:UIApplicationWillResignActiveNotification object:nil];
        if (@available(iOS 13.0, *)) {
            [nc addObserver:self selector:@selector(handleAppWillDeactivate:) name:UISceneWillDeactivateNotification object:nil];
        }
    }
    return self;
}

- (void)buildCameraLookPad {
    _cameraLookPad = [[PLCameraLookPadView alloc] initWithConfig:_cameraLookConfig];
    __weak typeof(self) weakSelf = self;
    _cameraLookPad.onMouseMove = ^(short dx, short dy) {
        typeof(self) strongSelf = weakSelf;
        if (strongSelf.onMouseMove) strongSelf.onMouseMove(dx, dy);
    };
    _cameraLookPad.onMouseButton = ^(int button, BOOL pressed) {
        typeof(self) strongSelf = weakSelf;
        if (strongSelf) [strongSelf setMouseButton:button pressed:pressed holder:strongSelf->_cameraLookPad];
    };
    _cameraLookPad.onConfigChanged = ^{
        typeof(self) strongSelf = weakSelf;
        [strongSelf setNeedsLayout];
        [strongSelf->_cameraLookPad syncAppearance];
    };
    [self insertSubview:_cameraLookPad atIndex:0];
}

- (void)dealloc {
    [NSNotificationCenter.defaultCenter removeObserver:self];
}

- (void)willMoveToWindow:(UIWindow *)newWindow {
    [super willMoveToWindow:newWindow];
    if (!newWindow) {
        [self releaseAllKeys];
    }
}

- (void)handleAppWillDeactivate:(NSNotification *)note {
    if (NSThread.isMainThread) {
        [self releaseAllKeys];
    } else {
        dispatch_async(dispatch_get_main_queue(), ^{
            [self releaseAllKeys];
        });
    }
}

- (NSUInteger)buttonCount {
    return _models.count;
}

- (void)setButtonsVisible:(BOOL)buttonsVisible {
    _buttonsVisible = buttonsVisible;
    [NSUserDefaults.standardUserDefaults setBool:buttonsVisible forKey:PLCustomButtonsVisibleKey];
    if (!buttonsVisible) [self releaseAllKeys];
    [self syncVisibility];
}

- (void)syncVisibility {
    BOOL show = _buttonsVisible || _editing;
    for (PLCustomButtonPadView *pad in _pads) {
        pad.hidden = !show;
    }
    _cameraLookPad.hidden = !(show && _cameraLookConfig.enabled);
    [_cameraLookPad syncAppearance];
}

- (void)setCameraLookEnabled:(BOOL)enabled {
    _cameraLookConfig.enabled = enabled;
    [_cameraLookConfig save];
    if (!enabled) {
        [_cameraLookPad forceRelease];
    }
    [self syncVisibility];
    [self setNeedsLayout];
}

- (NSMutableArray<PLCustomScreenButton *> *)loadModels {
    NSArray *raw = [NSUserDefaults.standardUserDefaults arrayForKey:PLCustomButtonsDefaultsKey];
    NSMutableArray<PLCustomScreenButton *> *result = [NSMutableArray array];
    if ([raw isKindOfClass:NSArray.class]) {
        for (id obj in raw) {
            PLCustomScreenButton *m = [PLCustomScreenButton fromDictionary:obj];
            if (m) [result addObject:m];
        }
    }
    return result;
}

- (void)saveModels {
    NSMutableArray *arr = [NSMutableArray arrayWithCapacity:_models.count];
    for (PLCustomScreenButton *m in _models) {
        [arr addObject:[m toDictionary]];
    }
    [NSUserDefaults.standardUserDefaults setObject:arr forKey:PLCustomButtonsDefaultsKey];
}

- (void)buildEditToolbar {
    _editToolbar = [[UIView alloc] initWithFrame:CGRectZero];
    _editToolbar.backgroundColor = [UIColor colorWithRed:16/255.0 green:21/255.0 blue:33/255.0 alpha:0.94];
    _editToolbar.layer.cornerRadius = 14;
    _editToolbar.layer.borderWidth = 1;
    _editToolbar.layer.borderColor = [UIColor colorWithWhite:1 alpha:0.18].CGColor;
    _editToolbar.hidden = YES;

    UIButton *addBtn = [self toolbarButton:@"＋ 添加" accent:YES action:@selector(openAddButtonEditor)];
    UIButton *presetBtn = [self toolbarButton:@"预设" accent:NO action:@selector(presentPresetPicker)];
    UIButton *camBtn = [self toolbarButton:@"3D视角" accent:NO action:@selector(openCameraLookSettings)];
    _editBtn = [self toolbarButton:@"修改" accent:NO action:@selector(editSelectedTapped)];
    _deleteBtn = [self toolbarButton:@"删除" accent:NO action:@selector(deleteSelectedTapped)];
    [_deleteBtn setTitleColor:[UIColor colorWithRed:255/255.0 green:138/255.0 blue:140/255.0 alpha:1] forState:UIControlStateNormal];
    UIButton *resetBtn = [self toolbarButton:@"清空" accent:NO action:@selector(resetAllTapped)];
    UIButton *doneBtn = [self toolbarButton:@"完成" accent:YES action:@selector(doneEditingTapped)];

    UIStackView *topRow = [[UIStackView alloc] initWithArrangedSubviews:@[addBtn, presetBtn, camBtn, _editBtn, _deleteBtn, resetBtn, doneBtn]];
    topRow.axis = UILayoutConstraintAxisHorizontal;
    topRow.spacing = 6;
    topRow.distribution = UIStackViewDistributionFillProportionally;

    UILabel *sizeLbl = [self sliderLabel:@"大小"];
    _sizeSlider = [UISlider new];
    _sizeSlider.minimumValue = 44;
    _sizeSlider.maximumValue = 120;
    _sizeSlider.value = 62;
    [_sizeSlider addTarget:self action:@selector(sizeSliderChanged:) forControlEvents:UIControlEventValueChanged];

    UILabel *opLbl = [self sliderLabel:@"透明"];
    _opacitySlider = [UISlider new];
    _opacitySlider.minimumValue = 0.25;
    _opacitySlider.maximumValue = 1.0;
    _opacitySlider.value = 0.78;
    [_opacitySlider addTarget:self action:@selector(opacitySliderChanged:) forControlEvents:UIControlEventValueChanged];

    UIStackView *sliderRow = [[UIStackView alloc] initWithArrangedSubviews:@[sizeLbl, _sizeSlider, opLbl, _opacitySlider]];
    sliderRow.axis = UILayoutConstraintAxisHorizontal;
    sliderRow.alignment = UIStackViewAlignmentCenter;
    sliderRow.spacing = 6;

    UIStackView *stack = [[UIStackView alloc] initWithArrangedSubviews:@[topRow, sliderRow]];
    stack.axis = UILayoutConstraintAxisVertical;
    stack.spacing = 8;
    stack.translatesAutoresizingMaskIntoConstraints = NO;
    [_editToolbar addSubview:stack];
    [NSLayoutConstraint activateConstraints:@[
        [stack.leadingAnchor constraintEqualToAnchor:_editToolbar.leadingAnchor constant:10],
        [stack.trailingAnchor constraintEqualToAnchor:_editToolbar.trailingAnchor constant:-10],
        [stack.topAnchor constraintEqualToAnchor:_editToolbar.topAnchor constant:8],
        [stack.bottomAnchor constraintEqualToAnchor:_editToolbar.bottomAnchor constant:-8],
    ]];
    [self addSubview:_editToolbar];
}

- (UIButton *)toolbarButton:(NSString *)title accent:(BOOL)accent action:(SEL)action {
    UIButton *btn = [UIButton buttonWithType:UIButtonTypeSystem];
    [btn setTitle:title forState:UIControlStateNormal];
    [btn setTitleColor:UIColor.whiteColor forState:UIControlStateNormal];
    btn.titleLabel.font = [UIFont systemFontOfSize:12 weight:UIFontWeightSemibold];
    btn.backgroundColor = accent
        ? [UIColor colorWithRed:50/255.0 green:97/255.0 blue:231/255.0 alpha:0.95]
        : [UIColor colorWithRed:34/255.0 green:44/255.0 blue:62/255.0 alpha:0.95];
    btn.layer.cornerRadius = 8;
    btn.contentEdgeInsets = UIEdgeInsetsMake(5, 8, 5, 8);
    [btn addTarget:self action:action forControlEvents:UIControlEventTouchUpInside];
    return btn;
}

- (UILabel *)sliderLabel:(NSString *)text {
    UILabel *lbl = [UILabel new];
    lbl.text = text;
    lbl.font = [UIFont systemFontOfSize:11 weight:UIFontWeightMedium];
    lbl.textColor = [UIColor colorWithWhite:0.84 alpha:1];
    [lbl setContentHuggingPriority:UILayoutPriorityRequired forAxis:UILayoutConstraintAxisHorizontal];
    return lbl;
}

- (void)rebuildPads {
    [self releaseAllKeys];
    for (PLCustomButtonPadView *pad in _pads) {
        [pad removeFromSuperview];
    }
    [_pads removeAllObjects];
    _selectedPad = nil;

    __weak typeof(self) weakSelf = self;
    for (PLCustomScreenButton *model in _models) {
        PLCustomButtonPadView *pad = [[PLCustomButtonPadView alloc] initWithModel:model];
        pad.editing = _editing;
        pad.onPressStateChanged = ^(PLCustomButtonPadView *p, BOOL pressed) {
            typeof(self) strongSelf = weakSelf;
            if (!strongSelf) return;
            char mods = (char)(((p.model.modifiers & 1) ? PLCBModShift : 0) |
                               ((p.model.modifiers & 2) ? PLCBModCtrl  : 0) |
                               ((p.model.modifiers & 4) ? PLCBModAlt   : 0) |
                               ((p.model.modifiers & 8) ? PLCBModMeta  : 0));
            short vk = (short)p.model.keyCode;
            if (mods == 0 && (vk == 0x01 || vk == 0x02 || vk == 0x04)) {
                int mouseBtn = (vk == 0x01) ? PLMouseButtonLeft : (vk == 0x02 ? PLMouseButtonRight : PLMouseButtonMiddle);
                [strongSelf setMouseButton:mouseBtn pressed:pressed holder:p];
                return;
            }
            if (mods != 0 && !strongSelf.onKeyEvent) {
                if (pressed && strongSelf.onChordTap) {
                    strongSelf.onChordTap(vk, mods);
                }
                return;
            }
            if (!strongSelf.onKeyEvent) return;
            NSString *keyId = [NSString stringWithFormat:@"%d:%d", (int)vk, (int)mods];
            NSValue *holder = [NSValue valueWithNonretainedObject:p];
            NSNumber *vkKey = @(vk);
            NSMutableSet<NSValue *> *holders = strongSelf->_activeHoldersByKey[keyId];
            if (pressed) {
                if (holders && [holders containsObject:holder]) return;
                if (!holders) {
                    holders = [NSMutableSet set];
                    strongSelf->_activeHoldersByKey[keyId] = holders;
                }
                [holders addObject:holder];

                for (int i = 0; i < 4; i++) {
                    char mask = kPLCBModTable[i].mask;
                    if (!(mods & mask)) continue;
                    NSNumber *modKey = @(mask);
                    NSMutableSet<NSValue *> *modHolders = strongSelf->_activeHoldersByModBit[modKey];
                    if (!modHolders) {
                        modHolders = [NSMutableSet set];
                        strongSelf->_activeHoldersByModBit[modKey] = modHolders;
                    }
                    BOOL modWasEmpty = (modHolders.count == 0);
                    [modHolders addObject:holder];
                    if (modWasEmpty && strongSelf->_activeHoldersByVK[@(kPLCBModTable[i].vk)].count == 0) {
                        strongSelf.onKeyEvent(kPLCBModTable[i].vk, [strongSelf activeModifierMask], YES);
                    }
                }

                NSMutableSet<NSValue *> *vkHolders = strongSelf->_activeHoldersByVK[vkKey];
                if (!vkHolders) {
                    vkHolders = [NSMutableSet set];
                    strongSelf->_activeHoldersByVK[vkKey] = vkHolders;
                }
                BOOL vkWasEmpty = (vkHolders.count == 0);
                [vkHolders addObject:holder];
                if (vkWasEmpty) {
                    strongSelf.onKeyEvent(vk, [strongSelf activeModifierMask], YES);
                }
            } else {
                if (!holders || ![holders containsObject:holder]) return;
                [holders removeObject:holder];
                if (holders.count == 0) {
                    [strongSelf->_activeHoldersByKey removeObjectForKey:keyId];
                }

                NSMutableSet<NSValue *> *vkHolders = strongSelf->_activeHoldersByVK[vkKey];
                if (vkHolders && [vkHolders containsObject:holder]) {
                    [vkHolders removeObject:holder];
                    if (vkHolders.count == 0) {
                        [strongSelf->_activeHoldersByVK removeObjectForKey:vkKey];
                        strongSelf.onKeyEvent(vk, [strongSelf activeModifierMask], NO);
                    }
                }

                for (int i = 3; i >= 0; i--) {
                    char mask = kPLCBModTable[i].mask;
                    if (!(mods & mask)) continue;
                    NSNumber *modKey = @(mask);
                    NSMutableSet<NSValue *> *modHolders = strongSelf->_activeHoldersByModBit[modKey];
                    if (modHolders && [modHolders containsObject:holder]) {
                        [modHolders removeObject:holder];
                        if (modHolders.count == 0) {
                            [strongSelf->_activeHoldersByModBit removeObjectForKey:modKey];
                            if (strongSelf->_activeHoldersByVK[@(kPLCBModTable[i].vk)].count == 0) {
                                strongSelf.onKeyEvent(kPLCBModTable[i].vk, [strongSelf activeModifierMask], NO);
                            }
                        }
                    }
                }
            }
        };
        pad.onSelectedForEdit = ^(PLCustomButtonPadView *p) {
            [weakSelf selectPadForEdit:p];
        };
        pad.onDragged = ^(PLCustomButtonPadView *p, CGPoint newCenter) {
            typeof(self) strongSelf = weakSelf;
            if (!strongSelf) return;
            CGFloat w = CGRectGetWidth(strongSelf.bounds);
            CGFloat h = CGRectGetHeight(strongSelf.bounds);
            if (w <= 0 || h <= 0) return;
            UIEdgeInsets safe = strongSelf.safeAreaInsets;
            CGFloat r = p.model.size * 0.5;
            CGFloat minX = safe.left + r + 4.0;
            CGFloat maxX = w - safe.right - r - 4.0;
            CGFloat minY = MAX(safe.top, strongSelf.topReservedHeight) + r + 4.0;
            CGFloat maxY = h - safe.bottom - MIN(strongSelf.bottomReservedHeight, h * 0.35) - r - 4.0;
            if (maxX < minX) minX = maxX = w * 0.5;
            if (maxY < minY) minY = maxY = h * 0.5;
            CGFloat cx = MAX(minX, MIN(maxX, newCenter.x));
            CGFloat cy = MAX(minY, MIN(maxY, newCenter.y));
            p.center = CGPointMake(cx, cy);
            p.model.centerX = cx / w;
            p.model.centerY = cy / h;
            [strongSelf saveModels];
        };
        [self insertSubview:pad belowSubview:_editToolbar];
        [_pads addObject:pad];
    }
    [self selectPadForEdit:_pads.firstObject];
    [self syncVisibility];
    [self setNeedsLayout];
}

- (void)selectPadForEdit:(nullable PLCustomButtonPadView *)pad {
    _selectedPad = pad;
    for (PLCustomButtonPadView *p in _pads) {
        p.selectedForEdit = (p == pad);
        [p syncAppearance];
    }
    BOOL hasSel = (pad != nil);
    _sizeSlider.enabled = hasSel;
    _opacitySlider.enabled = hasSel;
    _editBtn.enabled = hasSel;
    _deleteBtn.enabled = hasSel;
    if (pad) {
        _sizeSlider.value = (float)pad.model.size;
        _opacitySlider.value = (float)pad.model.opacity;
    }
}

- (void)setTopReservedHeight:(CGFloat)topReservedHeight {
    if (fabs(_topReservedHeight - topReservedHeight) < 0.5) return;
    _topReservedHeight = MAX(0.0, topReservedHeight);
    [self setNeedsLayout];
}

- (void)setBottomReservedHeight:(CGFloat)bottomReservedHeight {
    if (fabs(_bottomReservedHeight - bottomReservedHeight) < 0.5) return;
    _bottomReservedHeight = MAX(0.0, bottomReservedHeight);
    [self setNeedsLayout];
}

- (void)setLeftObstacleRect:(CGRect)leftObstacleRect {
    if (CGRectEqualToRect(_leftObstacleRect, leftObstacleRect)) return;
    _leftObstacleRect = leftObstacleRect;
    [self setNeedsLayout];
}

- (void)setRightObstacleRect:(CGRect)rightObstacleRect {
    if (CGRectEqualToRect(_rightObstacleRect, rightObstacleRect)) return;
    _rightObstacleRect = rightObstacleRect;
    [self setNeedsLayout];
}

- (void)layoutSubviews {
    [super layoutSubviews];
    CGFloat w = CGRectGetWidth(self.bounds);
    CGFloat h = CGRectGetHeight(self.bounds);
    if (w <= 0 || h <= 0) return;
    UIEdgeInsets safe = self.safeAreaInsets;

    CGFloat camW = MAX(80.0, MIN(w, _cameraLookConfig.widthRatio * w));
    CGFloat camH = MAX(80.0, MIN(h, _cameraLookConfig.heightRatio * h));
    CGFloat camCx = MAX(camW * 0.5, MIN(w - camW * 0.5, _cameraLookConfig.centerX * w));
    CGFloat camCy = MAX(camH * 0.5, MIN(h - camH * 0.5, _cameraLookConfig.centerY * h));
    _cameraLookPad.bounds = CGRectMake(0, 0, camW, camH);
    _cameraLookPad.center = CGPointMake(camCx, camCy);

    CGFloat reservedBottom = MIN(self.bottomReservedHeight, h * 0.35);
    for (PLCustomButtonPadView *pad in _pads) {
        CGFloat s = pad.model.size;
        CGFloat r = s * 0.5;
        CGFloat minX = safe.left + r + 4.0;
        CGFloat maxX = w - safe.right - r - 4.0;
        CGFloat minY = MAX(safe.top, self.topReservedHeight) + r + 4.0;
        CGFloat maxY = h - safe.bottom - reservedBottom - r - 4.0;
        if (maxX < minX) minX = maxX = w * 0.5;
        if (maxY < minY) minY = maxY = h * 0.5;
        CGFloat cx = MAX(minX, MIN(maxX, pad.model.centerX * w));
        CGFloat cy = MAX(minY, MIN(maxY, pad.model.centerY * h));
        if (!_editing) {
            CGRect padRect = CGRectMake(cx - r, cy - r, s, s);
            if (!CGRectIsEmpty(self.leftObstacleRect) &&
                CGRectIntersectsRect(padRect, CGRectInset(self.leftObstacleRect, -4.0, -4.0))) {
                cx = MAX(minX, MIN(maxX, CGRectGetMaxX(self.leftObstacleRect) + r + 6.0));
                padRect.origin.x = cx - r;
            }
            if (!CGRectIsEmpty(self.rightObstacleRect) &&
                CGRectIntersectsRect(padRect, CGRectInset(self.rightObstacleRect, -4.0, -4.0))) {
                cx = MAX(minX, MIN(maxX, CGRectGetMinX(self.rightObstacleRect) - r - 6.0));
            }
        }
        pad.bounds = CGRectMake(0, 0, s, s);
        pad.center = CGPointMake(cx, cy);
    }

    CGFloat tbW = MIN(w - 24, 460);
    CGFloat tbH = 80;
    CGFloat tbTop = MAX(10, MAX(safe.top + 8, self.topReservedHeight + 8));
    _editToolbar.frame = CGRectMake((w - tbW) * 0.5, tbTop, tbW, tbH);
}

- (UIView *)hitTest:(CGPoint)point withEvent:(UIEvent *)event {
    if (self.hidden || self.alpha < 0.01) return nil;
    if (_editing && !_editToolbar.hidden) {
        CGPoint tp = [self convertPoint:point toView:_editToolbar];
        if (CGRectContainsPoint(_editToolbar.bounds, tp)) {
            return [_editToolbar hitTest:tp withEvent:event];
        }
    }
    for (PLCustomButtonPadView *pad in _pads.reverseObjectEnumerator) {
        if (pad.hidden) continue;
        CGPoint pp = [self convertPoint:point toView:pad];
        if (CGRectContainsPoint(pad.bounds, pp)) {
            return [pad hitTest:pp withEvent:event];
        }
    }
    if (!_cameraLookPad.hidden) {
        CGPoint cp = [self convertPoint:point toView:_cameraLookPad];
        if (CGRectContainsPoint(_cameraLookPad.bounds, cp)) {
            return [_cameraLookPad hitTest:cp withEvent:event];
        }
    }
    return nil;
}

- (void)setEditing:(BOOL)editing animated:(BOOL)animated {
    _editing = editing;
    if (editing) {
        [self releaseAllKeys];
        _buttonsVisible = YES;
        [NSUserDefaults.standardUserDefaults setBool:YES forKey:PLCustomButtonsVisibleKey];
    } else {
        [self saveModels];
        [_cameraLookConfig save];
    }
    _cameraLookPad.editing = editing;
    [_cameraLookPad syncAppearance];
    for (PLCustomButtonPadView *pad in _pads) {
        pad.editing = editing;
        [pad syncAppearance];
    }
    [self syncVisibility];
    if (animated) {
        _editToolbar.hidden = NO;
        [UIView animateWithDuration:0.18 animations:^{
            self->_editToolbar.alpha = editing ? 1 : 0;
        } completion:^(__unused BOOL finished) {
            self->_editToolbar.hidden = !editing;
        }];
    } else {
        _editToolbar.hidden = !editing;
        _editToolbar.alpha = editing ? 1 : 0;
    }
    if (!editing && self.onEditFinished) {
        self.onEditFinished();
    }
}

- (char)activeModifierMask {
    char mask = 0;
    for (int i = 0; i < 4; i++) {
        if (_activeHoldersByModBit[@(kPLCBModTable[i].mask)].count > 0) {
            mask |= kPLCBModTable[i].mask;
        }
    }
    return mask;
}

- (void)setMouseButton:(int)button pressed:(BOOL)pressed holder:(id)holder {
    NSNumber *key = @(button);
    NSMutableSet *holders = _mouseHolders[key];
    NSValue *token = [NSValue valueWithNonretainedObject:holder];
    if (pressed) {
        if (!holders) _mouseHolders[key] = holders = [NSMutableSet set];
        if ([holders containsObject:token]) return;
        [holders addObject:token];
        if (holders.count == 1 && self.onMouseButton) self.onMouseButton(button, YES);
    } else if ([holders containsObject:token]) {
        [holders removeObject:token];
        if (!holders.count) {
            [_mouseHolders removeObjectForKey:key];
            if (self.onMouseButton) self.onMouseButton(button, NO);
        }
    }
}

- (void)releaseAllKeys {
    [_cameraLookPad forceRelease];
    for (PLCustomButtonPadView *pad in _pads) {
        [pad forceRelease];
    }
    for (NSNumber *button in _mouseHolders.allKeys) {
        [_mouseHolders removeObjectForKey:button];
        if (self.onMouseButton) self.onMouseButton(button.intValue, NO);
    }
    if (_activeHoldersByKey.count > 0 || _activeHoldersByVK.count > 0 || _activeHoldersByModBit.count > 0) {
        NSArray<NSNumber *> *remainingVKs = [_activeHoldersByVK.allKeys copy];
        char activeMods = [self activeModifierMask];
        [_activeHoldersByKey removeAllObjects];
        [_activeHoldersByVK removeAllObjects];
        [_activeHoldersByModBit removeAllObjects];
        if (self.onKeyEvent) {
            for (NSNumber *vkNum in remainingVKs) {
                self.onKeyEvent((short)vkNum.intValue, activeMods, NO);
            }
            for (int i = 3; i >= 0; i--) {
                char mask = kPLCBModTable[i].mask;
                if (activeMods & mask) {
                    activeMods &= (char)~mask;
                    self.onKeyEvent(kPLCBModTable[i].vk, activeMods, NO);
                }
            }
        }
    }
}

- (void)sizeSliderChanged:(UISlider *)slider {
    PLCustomButtonPadView *pad = _selectedPad;
    if (!pad) return;
    pad.model.size = round(slider.value);
    [self setNeedsLayout];
    [self saveModels];
}

- (void)opacitySliderChanged:(UISlider *)slider {
    PLCustomButtonPadView *pad = _selectedPad;
    if (!pad) return;
    pad.model.opacity = slider.value;
    [pad syncAppearance];
    [self saveModels];
}

- (void)openAddButtonEditor {
    UIViewController *vc = self.presenter;
    if (!vc) return;
    while (vc.presentedViewController && !vc.presentedViewController.isBeingDismissed) {
        vc = vc.presentedViewController;
    }
    PLCustomButtonEditorController *editor = [[PLCustomButtonEditorController alloc] initWithButton:nil];
    __weak typeof(self) weakSelf = self;
    editor.onSaved = ^(PLCustomScreenButton *btn) {
        typeof(self) strongSelf = weakSelf;
        if (!strongSelf || !btn) return;
        // Stagger new buttons slightly so multiple additions don't overlap identically
        NSUInteger idx = strongSelf->_models.count;
        btn.centerX = MAX(0.15, MIN(0.85, 0.78 - (idx % 4) * 0.11));
        btn.centerY = MAX(0.20, MIN(0.80, 0.68 - (idx / 4) * 0.14));
        [strongSelf->_models addObject:btn];
        [strongSelf saveModels];
        [strongSelf rebuildPads];
        [strongSelf selectPadForEdit:strongSelf->_pads.lastObject];
    };
    UINavigationController *nav = [[UINavigationController alloc] initWithRootViewController:editor];
    nav.modalPresentationStyle = UIModalPresentationFormSheet;
    [vc presentViewController:nav animated:YES completion:nil];
}

- (void)editSelectedTapped {
    PLCustomButtonPadView *pad = _selectedPad;
    UIViewController *vc = self.presenter;
    if (!pad || !vc) return;
    while (vc.presentedViewController && !vc.presentedViewController.isBeingDismissed) {
        vc = vc.presentedViewController;
    }
    PLCustomButtonEditorController *editor = [[PLCustomButtonEditorController alloc] initWithButton:pad.model];
    __weak typeof(self) weakSelf = self;
    editor.onSaved = ^(__unused PLCustomScreenButton *btn) {
        typeof(self) strongSelf = weakSelf;
        if (!strongSelf) return;
        [strongSelf saveModels];
        [pad syncAppearance];
    };
    UINavigationController *nav = [[UINavigationController alloc] initWithRootViewController:editor];
    nav.modalPresentationStyle = UIModalPresentationFormSheet;
    [vc presentViewController:nav animated:YES completion:nil];
}

- (void)deleteSelectedTapped {
    PLCustomButtonPadView *pad = _selectedPad;
    if (!pad) return;
    [_models removeObject:pad.model];
    [self saveModels];
    [self rebuildPads];
}

- (void)resetAllTapped {
    if (_models.count == 0) return;
    UIViewController *vc = self.presenter;
    if (!vc) return;
    while (vc.presentedViewController && !vc.presentedViewController.isBeingDismissed) {
        vc = vc.presentedViewController;
    }
    UIAlertController *alert = [UIAlertController
        alertControllerWithTitle:@"清空自定义按键"
        message:@"确定移除全部自定义屏幕按键吗？此操作不可撤销。"
        preferredStyle:UIAlertControllerStyleAlert];
    [alert addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:nil]];
    __weak typeof(self) weakSelf = self;
    [alert addAction:[UIAlertAction actionWithTitle:@"清空" style:UIAlertActionStyleDestructive handler:^(__unused UIAlertAction *action) {
        typeof(self) strongSelf = weakSelf;
        if (!strongSelf) return;
        [strongSelf->_models removeAllObjects];
        [strongSelf saveModels];
        [strongSelf rebuildPads];
    }]];
    [vc presentViewController:alert animated:YES completion:nil];
}

- (void)openCameraLookSettings {
    UIViewController *vc = self.presenter;
    if (!vc) return;
    while (vc.presentedViewController && !vc.presentedViewController.isBeingDismissed) {
        vc = vc.presentedViewController;
    }
    NSString *msg = [NSString stringWithFormat:@"当前：%@ · %@ · %.1fx",
                     _cameraLookConfig.enabled ? @"已开启" : @"已关闭",
                     [PLCameraLookPadConfig labelForMode:_cameraLookConfig.mode],
                     _cameraLookConfig.sensitivity];
    UIAlertController *sheet = [UIAlertController alertControllerWithTitle:@"3D 视角区域设置"
                                                                   message:msg
                                                            preferredStyle:UIAlertControllerStyleActionSheet];
    __weak typeof(self) weakSelf = self;
    [sheet addAction:[UIAlertAction actionWithTitle:_cameraLookConfig.enabled ? @"关闭右半屏 3D 视角区" : @"开启右半屏 3D 视角区"
                                              style:UIAlertActionStyleDefault
                                            handler:^(__unused UIAlertAction *a) {
        typeof(self) s = weakSelf;
        if (s) [s setCameraLookEnabled:!s->_cameraLookConfig.enabled];
    }]];
    [sheet addAction:[UIAlertAction actionWithTitle:@"模式：自由视角（FPS / 原神 / 黑神话）"
                                              style:UIAlertActionStyleDefault
                                            handler:^(__unused UIAlertAction *a) {
        typeof(self) s = weakSelf;
        if (!s) return;
        s->_cameraLookConfig.enabled = YES;
        s->_cameraLookConfig.mode = PLCameraLookPadModeFreeLook;
        [s->_cameraLookConfig save];
        [s syncVisibility];
    }]];
    [sheet addAction:[UIAlertAction actionWithTitle:@"模式：按住右键旋转（魔兽 / FF14 MMO）"
                                              style:UIAlertActionStyleDefault
                                            handler:^(__unused UIAlertAction *a) {
        typeof(self) s = weakSelf;
        if (!s) return;
        s->_cameraLookConfig.enabled = YES;
        s->_cameraLookConfig.mode = PLCameraLookPadModeRightDrag;
        [s->_cameraLookConfig save];
        [s syncVisibility];
    }]];
    [sheet addAction:[UIAlertAction actionWithTitle:@"灵敏度：0.8x（精细瞄准）"
                                              style:UIAlertActionStyleDefault
                                            handler:^(__unused UIAlertAction *a) {
        typeof(self) s = weakSelf;
        if (!s) return;
        s->_cameraLookConfig.sensitivity = 0.8;
        [s->_cameraLookConfig save];
        [s->_cameraLookPad syncAppearance];
    }]];
    [sheet addAction:[UIAlertAction actionWithTitle:@"灵敏度：1.2x（标准 3D）"
                                              style:UIAlertActionStyleDefault
                                            handler:^(__unused UIAlertAction *a) {
        typeof(self) s = weakSelf;
        if (!s) return;
        s->_cameraLookConfig.sensitivity = 1.2;
        [s->_cameraLookConfig save];
        [s->_cameraLookPad syncAppearance];
    }]];
    [sheet addAction:[UIAlertAction actionWithTitle:@"灵敏度：1.8x（快速转身）"
                                              style:UIAlertActionStyleDefault
                                            handler:^(__unused UIAlertAction *a) {
        typeof(self) s = weakSelf;
        if (!s) return;
        s->_cameraLookConfig.sensitivity = 1.8;
        [s->_cameraLookConfig save];
        [s->_cameraLookPad syncAppearance];
    }]];
    [sheet addAction:[UIAlertAction actionWithTitle:_cameraLookConfig.invertY ? @"取消反转 Y 轴" : @"反转 Y 轴"
                                              style:UIAlertActionStyleDefault
                                            handler:^(__unused UIAlertAction *a) {
        typeof(self) s = weakSelf;
        if (!s) return;
        s->_cameraLookConfig.invertY = !s->_cameraLookConfig.invertY;
        [s->_cameraLookConfig save];
        [s->_cameraLookPad syncAppearance];
    }]];
    [sheet addAction:[UIAlertAction actionWithTitle:@"重置为右半屏默认位置"
                                              style:UIAlertActionStyleDefault
                                            handler:^(__unused UIAlertAction *a) {
        typeof(self) s = weakSelf;
        if (!s) return;
        BOOL wasEnabled = s->_cameraLookConfig.enabled;
        [s->_cameraLookConfig resetToDefaults];
        s->_cameraLookConfig.enabled = wasEnabled;
        [s->_cameraLookConfig save];
        [s setNeedsLayout];
        [s->_cameraLookPad syncAppearance];
    }]];
    [sheet addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:nil]];
    sheet.popoverPresentationController.sourceView = _editToolbar ?: self;
    sheet.popoverPresentationController.sourceRect = (_editToolbar ?: self).bounds;
    [vc presentViewController:sheet animated:YES completion:nil];
}

- (void)presentPresetPicker {
    UIViewController *vc = self.presenter;
    if (!vc) return;
    while (vc.presentedViewController && !vc.presentedViewController.isBeingDismissed) {
        vc = vc.presentedViewController;
    }
    UIAlertController *sheet = [UIAlertController alertControllerWithTitle:@"热门 3D 游戏按键预设"
                                                                   message:@"自动配置右半屏 3D 视角区与常用键位"
                                                            preferredStyle:UIAlertControllerStyleActionSheet];
    __weak typeof(self) weakSelf = self;
    for (PLGameKeybindPreset *preset in [PLGameKeybindPreset builtInPresets]) {
        [sheet addAction:[UIAlertAction actionWithTitle:preset.name
                                                  style:UIAlertActionStyleDefault
                                                handler:^(__unused UIAlertAction *a) {
            [weakSelf applyBuiltInPresetWithId:preset.presetId];
        }]];
    }
    [sheet addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:nil]];
    sheet.popoverPresentationController.sourceView = _editToolbar ?: self;
    sheet.popoverPresentationController.sourceRect = (_editToolbar ?: self).bounds;
    [vc presentViewController:sheet animated:YES completion:nil];
}

- (BOOL)applyBuiltInPresetWithId:(NSString *)presetId {
    if (presetId.length == 0) return NO;
    for (PLGameKeybindPreset *preset in [PLGameKeybindPreset builtInPresets]) {
        if ([preset.presetId isEqualToString:presetId]) {
            [self releaseAllKeys];
            _models = [preset.buttons mutableCopy];
            _buttonsVisible = YES;
            [NSUserDefaults.standardUserDefaults setBool:YES forKey:PLCustomButtonsVisibleKey];
            [self saveModels];

            [_cameraLookConfig resetToDefaults];
            _cameraLookConfig.enabled = YES;
            _cameraLookConfig.mode = preset.lookMode;
            _cameraLookConfig.sensitivity = preset.lookSensitivity;
            [_cameraLookConfig save];

            [self rebuildPads];
            [self syncVisibility];
            [self setNeedsLayout];
            if (self.onPresetApplied) {
                self.onPresetApplied(preset);
            }
            return YES;
        }
    }
    return NO;
}

- (void)doneEditingTapped {
    [self setEditing:NO animated:YES];
}

- (nullable NSString *)exportButtonsJSONString {
    NSMutableArray *arr = [NSMutableArray arrayWithCapacity:_models.count];
    for (PLCustomScreenButton *m in _models) {
        [arr addObject:[m toDictionary]];
    }
    NSData *payloadData = [NSJSONSerialization dataWithJSONObject:arr options:0 error:nil];
    if (!payloadData) return nil;
    NSString *payloadStr = [[NSString alloc] initWithData:payloadData encoding:NSUTF8StringEncoding];
    NSDictionary *envelope = @{
        @"format": @"piulink-virtual-control-preset",
        @"version": @(1),
        @"kind": @"keys",
        @"presets": @[@{@"name": @"当前布局", @"data": payloadStr ?: @"[]"}],
    };
    NSData *envData = [NSJSONSerialization dataWithJSONObject:envelope options:NSJSONWritingPrettyPrinted error:nil];
    return envData ? [[NSString alloc] initWithData:envData encoding:NSUTF8StringEncoding] : nil;
}

- (BOOL)applyButtonsArrayJSONString:(NSString *)jsonString error:(NSError * _Nullable * _Nullable)error {
    NSData *raw = [jsonString dataUsingEncoding:NSUTF8StringEncoding];
    if (!raw) {
        if (error) *error = [NSError errorWithDomain:@"PiuLink.CustomButtons" code:1 userInfo:@{NSLocalizedDescriptionKey: @"无效的按键 JSON"}];
        return NO;
    }
    id parsed = [NSJSONSerialization JSONObjectWithData:raw options:0 error:error];
    if (![parsed isKindOfClass:NSArray.class]) {
        if (error && !*error) *error = [NSError errorWithDomain:@"PiuLink.CustomButtons" code:2 userInfo:@{NSLocalizedDescriptionKey: @"按键数据必须为数组"}];
        return NO;
    }
    NSArray *rawItems = (NSArray *)parsed;
    NSMutableArray<PLCustomScreenButton *> *next = [NSMutableArray arrayWithCapacity:rawItems.count];
    for (id obj in rawItems) {
        PLCustomScreenButton *btn = [PLCustomScreenButton fromDictionary:obj];
        if (!btn) {
            if (error) *error = [NSError errorWithDomain:@"PiuLink.CustomButtons" code:3 userInfo:@{NSLocalizedDescriptionKey: @"包含无效或不兼容的按键定义"}];
            return NO;
        }
        [next addObject:btn];
    }
    [self releaseAllKeys];
    _models = next;
    [self saveModels];
    [self rebuildPads];
    [self syncVisibility];
    return YES;
}

- (BOOL)importButtonsJSONString:(NSString *)jsonString error:(NSError * _Nullable * _Nullable)error {
    NSArray<PLVirtualControlPresetRecord *> *imported = [PLVirtualControlPresetStore importPresetsFromJSONString:jsonString forKind:PLVirtualControlKindKeys error:error];
    if (imported.count == 0) {
        return NO;
    }
    PLVirtualControlPresetRecord *first = imported.firstObject;
    // Only mark active after applying succeeds so failed imports never switch active preset.
    if (![self applyButtonsArrayJSONString:first.data error:error]) {
        return NO;
    }
    [PLVirtualControlPresetStore setActivePresetId:first.presetId forKind:PLVirtualControlKindKeys];
    return YES;
}

- (void)saveCurrentAsPresetNamed:(NSString *)name {
    NSMutableArray *arr = [NSMutableArray arrayWithCapacity:_models.count];
    for (PLCustomScreenButton *m in _models) {
        [arr addObject:[m toDictionary]];
    }
    NSData *data = [NSJSONSerialization dataWithJSONObject:arr options:0 error:nil];
    NSString *dataStr = data ? [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding] : @"[]";
    PLVirtualControlPresetRecord *rec = [PLVirtualControlPresetStore addOrUpdatePresetWithName:name data:dataStr forKind:PLVirtualControlKindKeys];
    [PLVirtualControlPresetStore setActivePresetId:rec.presetId forKind:PLVirtualControlKindKeys];
}

- (BOOL)applyPresetWithId:(NSString *)presetId {
    if (presetId.length == 0) return NO;
    for (PLVirtualControlPresetRecord *rec in [PLVirtualControlPresetStore presetsForKind:PLVirtualControlKindKeys]) {
        if ([rec.presetId isEqualToString:presetId]) {
            if ([self applyButtonsArrayJSONString:rec.data error:nil]) {
                [PLVirtualControlPresetStore setActivePresetId:rec.presetId forKind:PLVirtualControlKindKeys];
                return YES;
            }
            return NO;
        }
    }
    return NO;
}

@end
