#import "PLCustomButtons.h"
#import "PLGamepadLayout.h"
#import "PLRightDock.h"

static NSString *const PLCustomButtonsDefaultsKey = @"PiuLink.CustomScreenButtons.v1";
static NSString *const PLCustomButtonsVisibleKey = @"PiuLink.CustomScreenButtons.Visible.v1";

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
        _keys = [PLRightDockConfig availableKeys];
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
    NSMutableDictionary<NSNumber *, NSMutableSet<NSValue *> *> *_activeHoldersByVK;
    NSMutableDictionary<NSNumber *, NSMutableSet<NSValue *> *> *_activeHoldersByModBit;
    UIView *_editToolbar;
    UISlider *_sizeSlider;
    UISlider *_opacitySlider;
    UIButton *_editBtn;
    UIButton *_deleteBtn;
    __weak PLCustomButtonPadView *_selectedPad;
    BOOL _editing;
}

- (instancetype)initWithFrame:(CGRect)frame {
    self = [super initWithFrame:frame];
    if (self) {
        self.backgroundColor = UIColor.clearColor;
        self.multipleTouchEnabled = YES;
        self.exclusiveTouch = NO;
        _pads = [NSMutableArray array];
        _activeHoldersByKey = [NSMutableDictionary dictionary];
        _activeHoldersByVK = [NSMutableDictionary dictionary];
        _activeHoldersByModBit = [NSMutableDictionary dictionary];
        _models = [self loadModels];
        NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
        _buttonsVisible = [defaults objectForKey:PLCustomButtonsVisibleKey] == nil ? YES : [defaults boolForKey:PLCustomButtonsVisibleKey];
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
    _editBtn = [self toolbarButton:@"修改" accent:NO action:@selector(editSelectedTapped)];
    _deleteBtn = [self toolbarButton:@"删除" accent:NO action:@selector(deleteSelectedTapped)];
    [_deleteBtn setTitleColor:[UIColor colorWithRed:255/255.0 green:138/255.0 blue:140/255.0 alpha:1] forState:UIControlStateNormal];
    UIButton *resetBtn = [self toolbarButton:@"清空" accent:NO action:@selector(resetAllTapped)];
    UIButton *doneBtn = [self toolbarButton:@"完成" accent:YES action:@selector(doneEditingTapped)];

    UIStackView *topRow = [[UIStackView alloc] initWithArrangedSubviews:@[addBtn, _editBtn, _deleteBtn, resetBtn, doneBtn]];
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
            CGFloat r = p.model.size * 0.5;
            CGFloat cx = MAX(r, MIN(w - r, newCenter.x));
            CGFloat cy = MAX(r, MIN(h - r, newCenter.y));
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

- (void)layoutSubviews {
    [super layoutSubviews];
    CGFloat w = CGRectGetWidth(self.bounds);
    CGFloat h = CGRectGetHeight(self.bounds);
    if (w <= 0 || h <= 0) return;
    UIEdgeInsets safe = self.safeAreaInsets;

    for (PLCustomButtonPadView *pad in _pads) {
        CGFloat s = pad.model.size;
        CGFloat cx = MAX(s * 0.5, MIN(w - s * 0.5, pad.model.centerX * w));
        CGFloat cy = MAX(s * 0.5, MIN(h - s * 0.5, pad.model.centerY * h));
        pad.bounds = CGRectMake(0, 0, s, s);
        pad.center = CGPointMake(cx, cy);
    }

    CGFloat tbW = MIN(w - 24, 380);
    CGFloat tbH = 82;
    _editToolbar.frame = CGRectMake((w - tbW) * 0.5, MAX(12, safe.top + 8), tbW, tbH);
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
    }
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

- (void)releaseAllKeys {
    for (PLCustomButtonPadView *pad in _pads) {
        [pad forceRelease];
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
