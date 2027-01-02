#import "PLGamepadLayout.h"
#import <AVFoundation/AVFoundation.h>
#import <objc/runtime.h>

static NSString *const PLGamepadLayoutPortraitKey = @"PiuLink.GamepadLayout.Portrait.v1";
static NSString *const PLGamepadLayoutLandscapeKey = @"PiuLink.GamepadLayout.Landscape.v1";
static NSString *const PLPresetStoreRecordsPrefix = @"PiuLink.VirtualControlPresets.Records.v1.";
static NSString *const PLPresetStoreActivePrefix = @"PiuLink.VirtualControlPresets.Active.v1.";
static NSString *const PLPresetStoreSeededPrefix = @"PiuLink.VirtualControlPresets.Seeded.v1.";
static NSString *const PLPresetFormat = @"piulink-virtual-control-preset";
static const NSInteger PLPresetVersion = 1;
static const NSUInteger PLPresetMaxNameLength = 24;
static const NSUInteger PLPresetMaxImportCount = 50;
static const CGFloat PLCompactPresetScale = 0.82;

static const char PLGamepadBasePosKey = 0;
static const char PLGamepadBaseBoundsKey = 0;
static const char PLGamepadBaseGenKey = 0;
static NSString *const PLOnScreenControlsDidUpdateNotification = @"PiuLink.OnScreenControlsDidUpdate";

@implementation PLVirtualControlPresetRecord

- (NSDictionary *)toDictionary {
    return @{
        @"id": self.presetId ?: @"",
        @"name": self.name ?: @"",
        @"data": self.data ?: @"",
    };
}

+ (nullable instancetype)fromDictionary:(id)obj {
    if (![obj isKindOfClass:NSDictionary.class]) return nil;
    NSDictionary *dict = obj;
    NSString *name = [dict[@"name"] isKindOfClass:NSString.class] ? dict[@"name"] : nil;
    NSString *data = [dict[@"data"] isKindOfClass:NSString.class] ? dict[@"data"] : nil;
    if (name.length == 0 || data.length == 0) return nil;
    PLVirtualControlPresetRecord *rec = [PLVirtualControlPresetRecord new];
    NSString *pid = [dict[@"id"] isKindOfClass:NSString.class] ? dict[@"id"] : nil;
    rec.presetId = pid.length > 0 ? pid : NSUUID.UUID.UUIDString;
    rec.name = name;
    rec.data = data;
    return rec;
}

@end

@implementation PLVirtualControlPresetStore

+ (NSString *)kindId:(PLVirtualControlKind)kind {
    return kind == PLVirtualControlKindGamepad ? @"gamepad" : @"keys";
}

+ (NSString *)sanitizeName:(NSString *)raw {
    NSString *trimmed = [raw stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    if (trimmed.length == 0) return @"自定义布局";
    if (trimmed.length > PLPresetMaxNameLength) {
        return [trimmed substringToIndex:PLPresetMaxNameLength];
    }
    return trimmed;
}

+ (void)ensureSeededForKind:(PLVirtualControlKind)kind {
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    NSString *kid = [self kindId:kind];
    NSString *seededKey = [PLPresetStoreSeededPrefix stringByAppendingString:kid];
    if ([defaults boolForKey:seededKey]) return;

    NSMutableArray *records = [NSMutableArray array];
    if (kind == PLVirtualControlKindGamepad) {
        NSArray<NSNumber *> *presets = @[@(PLGamepadLayoutPresetStandard), @(PLGamepadLayoutPresetCompact), @(PLGamepadLayoutPresetLeftHanded)];
        for (NSNumber *num in presets) {
            PLGamepadLayoutPreset p = (PLGamepadLayoutPreset)num.integerValue;
            PLGamepadLayoutConfig *cfg = [PLGamepadLayoutConfig configForPreset:p];
            PLVirtualControlPresetRecord *rec = [PLVirtualControlPresetRecord new];
            rec.presetId = [NSString stringWithFormat:@"builtin_gamepad_%ld", (long)p];
            rec.name = [PLGamepadLayoutConfig nameForPreset:p];
            rec.data = [cfg toJSONString];
            [records addObject:[rec toDictionary]];
        }
        [defaults setObject:@"builtin_gamepad_0" forKey:[PLPresetStoreActivePrefix stringByAppendingString:kid]];
    }
    [defaults setObject:records forKey:[PLPresetStoreRecordsPrefix stringByAppendingString:kid]];
    [defaults setBool:YES forKey:seededKey];
}

+ (NSArray<PLVirtualControlPresetRecord *> *)presetsForKind:(PLVirtualControlKind)kind {
    [self ensureSeededForKind:kind];
    NSString *key = [PLPresetStoreRecordsPrefix stringByAppendingString:[self kindId:kind]];
    NSArray *raw = [NSUserDefaults.standardUserDefaults arrayForKey:key];
    NSMutableArray<PLVirtualControlPresetRecord *> *result = [NSMutableArray array];
    if ([raw isKindOfClass:NSArray.class]) {
        for (id obj in raw) {
            PLVirtualControlPresetRecord *rec = [PLVirtualControlPresetRecord fromDictionary:obj];
            if (rec) [result addObject:rec];
        }
    }
    return result;
}

+ (void)savePresets:(NSArray<PLVirtualControlPresetRecord *> *)presets forKind:(PLVirtualControlKind)kind {
    NSMutableArray *arr = [NSMutableArray arrayWithCapacity:presets.count];
    for (PLVirtualControlPresetRecord *rec in presets) {
        [arr addObject:[rec toDictionary]];
    }
    NSString *key = [PLPresetStoreRecordsPrefix stringByAppendingString:[self kindId:kind]];
    [NSUserDefaults.standardUserDefaults setObject:arr forKey:key];
}

+ (nullable NSString *)activePresetIdForKind:(PLVirtualControlKind)kind {
    [self ensureSeededForKind:kind];
    NSString *key = [PLPresetStoreActivePrefix stringByAppendingString:[self kindId:kind]];
    return [NSUserDefaults.standardUserDefaults stringForKey:key];
}

+ (void)setActivePresetId:(nullable NSString *)presetId forKind:(PLVirtualControlKind)kind {
    NSString *key = [PLPresetStoreActivePrefix stringByAppendingString:[self kindId:kind]];
    if (presetId.length > 0) {
        [NSUserDefaults.standardUserDefaults setObject:presetId forKey:key];
    } else {
        [NSUserDefaults.standardUserDefaults removeObjectForKey:key];
    }
}

+ (nullable PLVirtualControlPresetRecord *)activePresetForKind:(PLVirtualControlKind)kind {
    NSString *activeId = [self activePresetIdForKind:kind];
    if (activeId.length == 0) return nil;
    for (PLVirtualControlPresetRecord *rec in [self presetsForKind:kind]) {
        if ([rec.presetId isEqualToString:activeId]) return rec;
    }
    return nil;
}

+ (PLVirtualControlPresetRecord *)addOrUpdatePresetWithName:(NSString *)name
                                                       data:(NSString *)data
                                                    forKind:(PLVirtualControlKind)kind {
    NSString *cleanName = [self sanitizeName:name];
    NSMutableArray<PLVirtualControlPresetRecord *> *list = [[self presetsForKind:kind] mutableCopy];
    for (PLVirtualControlPresetRecord *rec in list) {
        if ([rec.name isEqualToString:cleanName]) {
            rec.data = data ?: @"";
            [self savePresets:list forKind:kind];
            return rec;
        }
    }
    PLVirtualControlPresetRecord *created = [PLVirtualControlPresetRecord new];
    created.presetId = NSUUID.UUID.UUIDString;
    created.name = cleanName;
    created.data = data ?: @"";
    [list addObject:created];
    [self savePresets:list forKind:kind];
    return created;
}

+ (BOOL)renamePresetWithId:(NSString *)presetId
                    toName:(NSString *)newName
                   forKind:(PLVirtualControlKind)kind {
    if (presetId.length == 0) return NO;
    NSString *cleanName = [self sanitizeName:newName];
    NSMutableArray<PLVirtualControlPresetRecord *> *list = [[self presetsForKind:kind] mutableCopy];
    for (PLVirtualControlPresetRecord *rec in list) {
        if ([rec.presetId isEqualToString:presetId]) {
            rec.name = cleanName;
            [self savePresets:list forKind:kind];
            return YES;
        }
    }
    return NO;
}

+ (BOOL)deletePresetWithId:(NSString *)presetId forKind:(PLVirtualControlKind)kind {
    if (presetId.length == 0) return NO;
    NSMutableArray<PLVirtualControlPresetRecord *> *list = [[self presetsForKind:kind] mutableCopy];
    NSInteger idx = NSNotFound;
    for (NSInteger i = 0; i < (NSInteger)list.count; i++) {
        if ([list[i].presetId isEqualToString:presetId]) {
            idx = i;
            break;
        }
    }
    if (idx == NSNotFound) return NO;
    [list removeObjectAtIndex:idx];
    [self savePresets:list forKind:kind];
    if ([[self activePresetIdForKind:kind] isEqualToString:presetId]) {
        [self setActivePresetId:list.firstObject.presetId forKind:kind];
    }
    return YES;
}

+ (nullable NSString *)exportJSONStringForKind:(PLVirtualControlKind)kind
                                      presetId:(nullable NSString *)presetId {
    NSArray<PLVirtualControlPresetRecord *> *all = [self presetsForKind:kind];
    NSMutableArray *payload = [NSMutableArray array];
    for (PLVirtualControlPresetRecord *rec in all) {
        if (presetId.length > 0 && ![rec.presetId isEqualToString:presetId]) continue;
        [payload addObject:@{@"name": rec.name ?: @"", @"data": rec.data ?: @""}];
    }
    if (payload.count == 0) return nil;
    NSDictionary *envelope = @{
        @"format": PLPresetFormat,
        @"version": @(PLPresetVersion),
        @"kind": [self kindId:kind],
        @"presets": payload,
    };
    NSData *data = [NSJSONSerialization dataWithJSONObject:envelope options:NSJSONWritingPrettyPrinted error:nil];
    return data ? [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding] : nil;
}

+ (BOOL)isValidKeysPresetData:(NSString *)data {
    NSData *raw = [data dataUsingEncoding:NSUTF8StringEncoding];
    if (!raw) return NO;
    id parsed = [NSJSONSerialization JSONObjectWithData:raw options:0 error:nil];
    if (![parsed isKindOfClass:NSArray.class]) return NO;
    for (id obj in (NSArray *)parsed) {
        if (![obj isKindOfClass:NSDictionary.class]) return NO;
        NSDictionary *dict = (NSDictionary *)obj;
        if (![dict[@"keyCode"] isKindOfClass:NSNumber.class] || [dict[@"keyCode"] integerValue] <= 0) {
            return NO;
        }
        if (![dict[@"centerX"] isKindOfClass:NSNumber.class] ||
            ![dict[@"centerY"] isKindOfClass:NSNumber.class] ||
            ![dict[@"size"] isKindOfClass:NSNumber.class]) {
            return NO;
        }
    }
    return YES;
}

+ (NSArray<PLVirtualControlPresetRecord *> *)importPresetsFromJSONString:(NSString *)jsonString
                                                                 forKind:(PLVirtualControlKind)kind
                                                                   error:(NSError * _Nullable * _Nullable)error {
    NSData *raw = [jsonString dataUsingEncoding:NSUTF8StringEncoding];
    if (!raw) {
        if (error) *error = [NSError errorWithDomain:@"PiuLink.VirtualControlPreset" code:1 userInfo:@{NSLocalizedDescriptionKey: @"无效的 JSON 文本"}];
        return @[];
    }
    id parsed = [NSJSONSerialization JSONObjectWithData:raw options:0 error:error];
    if (![parsed isKindOfClass:NSDictionary.class]) {
        if (error && !*error) *error = [NSError errorWithDomain:@"PiuLink.VirtualControlPreset" code:2 userInfo:@{NSLocalizedDescriptionKey: @"预设格式不正确"}];
        return @[];
    }
    NSDictionary *env = parsed;
    if (![env[@"format"] isKindOfClass:NSString.class] || ![env[@"format"] isEqualToString:PLPresetFormat]) {
        if (error) *error = [NSError errorWithDomain:@"PiuLink.VirtualControlPreset" code:3 userInfo:@{NSLocalizedDescriptionKey: @"不是 PiuLink 虚拟控制预设文件"}];
        return @[];
    }
    if (![env[@"version"] isKindOfClass:NSNumber.class] || [env[@"version"] integerValue] != PLPresetVersion) {
        if (error) *error = [NSError errorWithDomain:@"PiuLink.VirtualControlPreset" code:4 userInfo:@{NSLocalizedDescriptionKey: @"不支持的虚拟控制预设版本"}];
        return @[];
    }
    NSString *expectedKind = [self kindId:kind];
    NSString *fileKind = [env[@"kind"] isKindOfClass:NSString.class] ? env[@"kind"] : @"";
    if (![fileKind isEqualToString:expectedKind]) {
        if (error) *error = [NSError errorWithDomain:@"PiuLink.VirtualControlPreset" code:4 userInfo:@{NSLocalizedDescriptionKey: @"预设类型不匹配"}];
        return @[];
    }
    NSArray *items = [env[@"presets"] isKindOfClass:NSArray.class] ? env[@"presets"] : @[];
    if (items.count == 0 || items.count > PLPresetMaxImportCount) {
        if (error) *error = [NSError errorWithDomain:@"PiuLink.VirtualControlPreset" code:5 userInfo:@{NSLocalizedDescriptionKey: @"预设数量超出范围"}];
        return @[];
    }
    NSMutableArray<PLVirtualControlPresetRecord *> *imported = [NSMutableArray array];
    for (id item in items) {
        if (![item isKindOfClass:NSDictionary.class]) continue;
        NSString *name = [item[@"name"] isKindOfClass:NSString.class] ? item[@"name"] : nil;
        NSString *data = [item[@"data"] isKindOfClass:NSString.class] ? item[@"data"] : nil;
        if (name.length == 0 || data.length == 0) continue;
        if (kind == PLVirtualControlKindGamepad && ![PLGamepadLayoutConfig fromJSONString:data]) {
            continue;
        }
        if (kind == PLVirtualControlKindKeys && ![self isValidKeysPresetData:data]) {
            continue;
        }
        PLVirtualControlPresetRecord *rec = [self addOrUpdatePresetWithName:name data:data forKind:kind];
        [imported addObject:rec];
    }
    if (imported.count == 0) {
        if (error) *error = [NSError errorWithDomain:@"PiuLink.VirtualControlPreset" code:6 userInfo:@{NSLocalizedDescriptionKey: @"没有可导入的有效预设"}];
        return @[];
    }
    return imported;
}

@end

@implementation PLGamepadLayoutConfig

+ (NSArray<NSString *> *)presetNames {
    return @[@"标准布局", @"紧凑布局", @"左手模式"];
}

+ (NSString *)nameForPreset:(PLGamepadLayoutPreset)preset {
    switch (preset) {
        case PLGamepadLayoutPresetCompact:    return @"紧凑布局";
        case PLGamepadLayoutPresetLeftHanded: return @"左手模式";
        case PLGamepadLayoutPresetCustom:     return @"自定义布局";
        case PLGamepadLayoutPresetStandard:
        default:                              return @"标准布局";
    }
}

+ (instancetype)defaultConfig {
    PLGamepadLayoutConfig *cfg = [PLGamepadLayoutConfig new];
    cfg.offsetX = 0.0;
    cfg.offsetY = 0.0;
    cfg.scale = 1.0;
    cfg.opacity = 0.72;
    cfg.mirrorX = NO;
    cfg.preset = PLGamepadLayoutPresetStandard;
    return cfg;
}

+ (instancetype)configForPreset:(PLGamepadLayoutPreset)preset {
    PLGamepadLayoutConfig *cfg = [self defaultConfig];
    [cfg applyPreset:preset];
    return cfg;
}

- (void)applyPreset:(PLGamepadLayoutPreset)preset {
    self.preset = preset;
    switch (preset) {
        case PLGamepadLayoutPresetCompact:
            self.scale = PLCompactPresetScale;
            self.mirrorX = NO;
            self.offsetX = 0.0;
            self.offsetY = 0.0;
            break;
        case PLGamepadLayoutPresetLeftHanded:
            self.scale = 1.0;
            self.mirrorX = YES;
            self.offsetX = 0.0;
            self.offsetY = 0.0;
            break;
        case PLGamepadLayoutPresetStandard:
        default:
            self.scale = 1.0;
            self.mirrorX = NO;
            self.offsetX = 0.0;
            self.offsetY = 0.0;
            self.preset = PLGamepadLayoutPresetStandard;
            break;
    }
}

+ (NSString *)presetSlugForPreset:(PLGamepadLayoutPreset)preset {
    switch (preset) {
        case PLGamepadLayoutPresetCompact:    return @"compact";
        case PLGamepadLayoutPresetLeftHanded: return @"left_handed";
        case PLGamepadLayoutPresetCustom:     return @"custom";
        case PLGamepadLayoutPresetStandard:
        default:                              return @"standard";
    }
}

+ (PLGamepadLayoutPreset)presetFromValue:(id)value {
    if ([value isKindOfClass:NSString.class]) {
        NSString *slug = [[(NSString *)value stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet] lowercaseString];
        if ([slug isEqualToString:@"compact"]) return PLGamepadLayoutPresetCompact;
        if ([slug isEqualToString:@"left_handed"] || [slug isEqualToString:@"lefthanded"] || [slug isEqualToString:@"left-handed"]) return PLGamepadLayoutPresetLeftHanded;
        if ([slug isEqualToString:@"custom"]) return PLGamepadLayoutPresetCustom;
        if ([slug isEqualToString:@"standard"]) return PLGamepadLayoutPresetStandard;
        NSInteger parsed = 0;
        NSScanner *scanner = [NSScanner scannerWithString:slug];
        if ([scanner scanInteger:&parsed] && scanner.isAtEnd) {
            if (parsed == PLGamepadLayoutPresetCompact) return PLGamepadLayoutPresetCompact;
            if (parsed == PLGamepadLayoutPresetLeftHanded) return PLGamepadLayoutPresetLeftHanded;
            if (parsed == PLGamepadLayoutPresetCustom || parsed == 3) return PLGamepadLayoutPresetCustom;
        }
        return PLGamepadLayoutPresetStandard;
    }
    if ([value isKindOfClass:NSNumber.class]) {
        switch ([(NSNumber *)value integerValue]) {
            case PLGamepadLayoutPresetCompact:    return PLGamepadLayoutPresetCompact;
            case PLGamepadLayoutPresetLeftHanded: return PLGamepadLayoutPresetLeftHanded;
            case PLGamepadLayoutPresetCustom:
            case 3:                               return PLGamepadLayoutPresetCustom;
            default:                              return PLGamepadLayoutPresetStandard;
        }
    }
    return PLGamepadLayoutPresetStandard;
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
        if (dict[@"mirrorX"]) cfg.mirrorX = [dict[@"mirrorX"] boolValue];
        if (dict[@"preset"])  cfg.preset  = [self presetFromValue:dict[@"preset"]];
    }
    return cfg;
}

- (void)saveForLandscape:(BOOL)landscape {
    [NSUserDefaults.standardUserDefaults setObject:@{
        @"offsetX": @(self.offsetX),
        @"offsetY": @(self.offsetY),
        @"scale": @(self.scale),
        @"opacity": @(self.opacity),
        @"mirrorX": @(self.mirrorX),
        @"preset": [PLGamepadLayoutConfig presetSlugForPreset:self.preset],
    } forKey:[PLGamepadLayoutConfig keyForLandscape:landscape]];
}

+ (void)resetForLandscape:(BOOL)landscape {
    [NSUserDefaults.standardUserDefaults removeObjectForKey:[self keyForLandscape:landscape]];
}

- (NSString *)toJSONString {
    NSDictionary *dict = @{
        @"offsetX": @(self.offsetX),
        @"offsetY": @(self.offsetY),
        @"scale": @(self.scale),
        @"opacity": @(self.opacity),
        @"mirrorX": @(self.mirrorX),
        @"preset": [PLGamepadLayoutConfig presetSlugForPreset:self.preset],
    };
    NSData *data = [NSJSONSerialization dataWithJSONObject:dict options:0 error:nil];
    return data ? [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding] : @"{}";
}

+ (nullable instancetype)fromJSONString:(NSString *)jsonString {
    NSData *raw = [jsonString dataUsingEncoding:NSUTF8StringEncoding];
    if (!raw) return nil;
    id parsed = [NSJSONSerialization JSONObjectWithData:raw options:0 error:nil];
    if (![parsed isKindOfClass:NSDictionary.class]) return nil;
    NSDictionary *dict = parsed;
    PLGamepadLayoutConfig *cfg = [self defaultConfig];
    if (dict[@"offsetX"]) cfg.offsetX = MAX(-0.25, MIN(0.25, [dict[@"offsetX"] doubleValue]));
    if (dict[@"offsetY"]) cfg.offsetY = MAX(-0.35, MIN(0.25, [dict[@"offsetY"] doubleValue]));
    if (dict[@"scale"])   cfg.scale   = MAX(0.65, MIN(1.45, [dict[@"scale"] doubleValue]));
    if (dict[@"opacity"]) cfg.opacity = MAX(0.20, MIN(1.0,  [dict[@"opacity"] doubleValue]));
    if (dict[@"mirrorX"]) cfg.mirrorX = [dict[@"mirrorX"] boolValue];
    if (dict[@"preset"])  cfg.preset  = [self presetFromValue:dict[@"preset"]];
    return cfg;
}

@end

@implementation PLGamepadLayoutOverlayView {
    UIView *_toolbar;
    UISlider *_scaleSlider;
    UISlider *_opacitySlider;
    UISegmentedControl *_presetControl;
    UILabel *_hintLabel;
    PLGamepadLayoutConfig *_config;
    CGSize _lastAppliedSize;
    BOOL _lastLandscape;
    BOOL _editing;
    CGPoint _dragStartPoint;
    CGFloat _dragStartOffsetX;
    CGFloat _dragStartOffsetY;
    NSHashTable<CALayer *> *_trackedLayers;
    NSUInteger _baseFrameGeneration;
}

- (instancetype)initWithFrame:(CGRect)frame {
    self = [super initWithFrame:frame];
    if (self) {
        self.backgroundColor = UIColor.clearColor;
        self.userInteractionEnabled = NO;
        _lastLandscape = CGRectGetWidth(frame) > CGRectGetHeight(frame);
        _config = [PLGamepadLayoutConfig loadForLandscape:_lastLandscape];
        _trackedLayers = [NSHashTable weakObjectsHashTable];
        _baseFrameGeneration = 1;
        [self buildToolbar];
        [[NSNotificationCenter defaultCenter] addObserver:self
                                                 selector:@selector(handleOnScreenControlsDidUpdate:)
                                                     name:PLOnScreenControlsDidUpdateNotification
                                                   object:nil];
    }
    return self;
}

- (void)dealloc {
    [[NSNotificationCenter defaultCenter] removeObserver:self];
}

- (void)handleOnScreenControlsDidUpdate:(NSNotification *)notification {
    UIView *sv = self.targetStreamView;
    if (!sv || (notification.object != nil && notification.object != sv)) return;
    CGSize containerSize = sv.bounds.size;
    if (containerSize.width > 0 && containerSize.height > 0) {
        BOOL landscape = [self isLandscape];
        if (landscape != _lastLandscape) {
            _lastLandscape = landscape;
            _config = [PLGamepadLayoutConfig loadForLandscape:landscape];
            [self syncControlsFromConfig];
        }
        _lastAppliedSize = containerSize;
    }
    [self clearCachedBaseFrames];
    [self reapplyLayout];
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

    _presetControl = [[UISegmentedControl alloc] initWithItems:[PLGamepadLayoutConfig presetNames]];
    _presetControl.selectedSegmentIndex = (_config.preset >= 0 && _config.preset < 3) ? _config.preset : UISegmentedControlNoSegment;
    [_presetControl addTarget:self action:@selector(presetSegmentChanged:) forControlEvents:UIControlEventValueChanged];

    UIStackView *stack = [[UIStackView alloc] initWithArrangedSubviews:@[topRow, _presetControl, sliderRow]];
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
    // The viewport shrinks while typing. Use the window for rotation and iPad split view.
    UIWindow *window = self.targetStreamView.window ?: self.window;
    CGSize size = window ? window.bounds.size : self.bounds.size;
    return size.width > size.height;
}

- (void)layoutSubviews {
    [super layoutSubviews];
    CGFloat w = CGRectGetWidth(self.bounds);
    CGFloat h = CGRectGetHeight(self.bounds);
    if (w <= 0 || h <= 0) return;

    UIEdgeInsets safe = self.safeAreaInsets;
    CGFloat tbW = MIN(w - 24, 380);
    CGFloat tbTop = MAX(10, MAX(safe.top + 8, self.topReservedHeight + 8));
    _toolbar.frame = CGRectMake((w - tbW) * 0.5, tbTop, tbW, 110);

    CGSize containerSize = self.targetStreamView ? self.targetStreamView.bounds.size : self.bounds.size;
    BOOL landscape = [self isLandscape];
    BOOL rotated = landscape != _lastLandscape;
    if (rotated || !CGSizeEqualToSize(containerSize, _lastAppliedSize)) {
        _lastAppliedSize = containerSize;
        if (rotated) {
            _lastLandscape = landscape;
            _config = [PLGamepadLayoutConfig loadForLandscape:landscape];
            [self syncControlsFromConfig];
        }
        // Only the controls-updated notification establishes fresh base frames.
        // Re-caching the transformed layers here would accumulate the keyboard offset.
        [self reapplyLayout];
    }
}

- (void)clearCachedBaseFrames {
    _baseFrameGeneration += 1;
    if (_baseFrameGeneration == 0) _baseFrameGeneration = 1;
    for (CALayer *layer in _trackedLayers.allObjects) {
        objc_setAssociatedObject(layer, &PLGamepadBasePosKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        objc_setAssociatedObject(layer, &PLGamepadBaseBoundsKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        objc_setAssociatedObject(layer, &PLGamepadBaseGenKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    }
    [_trackedLayers removeAllObjects];
    UIView *sv = self.targetStreamView;
    if (!sv) return;
    for (CALayer *layer in sv.layer.sublayers) {
        objc_setAssociatedObject(layer, &PLGamepadBasePosKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        objc_setAssociatedObject(layer, &PLGamepadBaseBoundsKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        objc_setAssociatedObject(layer, &PLGamepadBaseGenKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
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
    CGFloat clampedReserved = MAX(0.0, MIN(self.bottomReservedHeight, h * 0.45));
    CGFloat clampedTopReserved = MAX(0.0, MIN(self.topReservedHeight, h * 0.35));
    CGFloat bottomMargin = safe.bottom + clampedReserved + 8;
    CGFloat leftMargin = MAX(8, safe.left + 6);
    CGFloat rightMargin = MAX(8, safe.right + 6);
    CGFloat topMargin = MAX(8, MAX(safe.top + 6, clampedTopReserved + 6));

    CGFloat dx = _config.offsetX * w;
    CGFloat dy = _config.offsetY * h;
    CGFloat scale = _config.scale;
    float opacity = (float)_config.opacity;

    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    NSMutableDictionary<NSString *,NSValue *> *groups = [NSMutableDictionary dictionary];
    for (CALayer *layer in sv.layer.sublayers) {
        if (![self isOnScreenControlLayer:layer]) continue;

        NSValue *basePosVal = objc_getAssociatedObject(layer, &PLGamepadBasePosKey);
        NSValue *baseBoundsVal = objc_getAssociatedObject(layer, &PLGamepadBaseBoundsKey);
        NSNumber *baseGenVal = objc_getAssociatedObject(layer, &PLGamepadBaseGenKey);
        CGPoint basePos;
        CGRect baseBounds;
        if (basePosVal && baseBoundsVal && baseGenVal && baseGenVal.unsignedIntegerValue == _baseFrameGeneration) {
            basePos = basePosVal.CGPointValue;
            baseBounds = baseBoundsVal.CGRectValue;
        } else {
            basePos = layer.position;
            baseBounds = layer.bounds;
            objc_setAssociatedObject(layer, &PLGamepadBasePosKey, [NSValue valueWithCGPoint:basePos], OBJC_ASSOCIATION_RETAIN_NONATOMIC);
            objc_setAssociatedObject(layer, &PLGamepadBaseBoundsKey, [NSValue valueWithCGRect:baseBounds], OBJC_ASSOCIATION_RETAIN_NONATOMIC);
            objc_setAssociatedObject(layer, &PLGamepadBaseGenKey, @(_baseFrameGeneration), OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        }
        [_trackedLayers addObject:layer];
        NSString *group = [layer valueForKey:@"plLayoutGroup"];
        if (group) {
            CGRect frame = CGRectMake(basePos.x - CGRectGetWidth(baseBounds) / 2,
                                      basePos.y - CGRectGetHeight(baseBounds) / 2,
                                      CGRectGetWidth(baseBounds), CGRectGetHeight(baseBounds));
            if (groups[group]) frame = CGRectUnion(groups[group].CGRectValue, frame);
            groups[group] = [NSValue valueWithCGRect:frame];
        }
    }
    for (CALayer *layer in sv.layer.sublayers) {
        if (![self isOnScreenControlLayer:layer]) continue;
        CGPoint basePos = [objc_getAssociatedObject(layer, &PLGamepadBasePosKey) CGPointValue];
        CGRect baseBounds = [objc_getAssociatedObject(layer, &PLGamepadBaseBoundsKey) CGRectValue];
        CGPoint memberOffset = CGPointZero;
        NSString *group = [layer valueForKey:@"plLayoutGroup"];
        if (group && groups[group]) {
            baseBounds = groups[group].CGRectValue;
            CGPoint center = CGPointMake(CGRectGetMidX(baseBounds), CGRectGetMidY(baseBounds));
            memberOffset = CGPointMake((basePos.x - center.x) * scale, (basePos.y - center.y) * scale);
            basePos = center;
        }

        CGFloat halfW = baseBounds.size.width * scale * 0.5;
        CGFloat halfH = baseBounds.size.height * scale * 0.5;
        // Shift layers in bottom half upward to avoid bottom shortcut bar & home indicator
        CGFloat safeShiftY = (basePos.y > h * 0.45) ? -clampedReserved : 0;
        CGFloat mirroredX = _config.mirrorX ? (w - basePos.x) : basePos.x;
        CGFloat targetX = mirroredX + dx;
        CGFloat targetY = basePos.y + dy + safeShiftY;

        CGFloat minX = leftMargin + halfW;
        CGFloat maxX = w - rightMargin - halfW;
        targetX = (minX > maxX) ? (minX + maxX) * 0.5 : MAX(minX, MIN(maxX, targetX));

        CGFloat minY = topMargin + halfH;
        CGFloat maxY = h - bottomMargin - halfH;
        targetY = (minY > maxY) ? minY : MAX(minY, MIN(maxY, targetY));

        CGRect layerRect = CGRectMake(targetX - halfW, targetY - halfH, halfW * 2.0, halfH * 2.0);
        if (!CGRectIsEmpty(self.leftObstacleRect) &&
            CGRectIntersectsRect(layerRect, CGRectInset(self.leftObstacleRect, -4.0, -4.0))) {
            targetX = MIN(maxX, MAX(minX, CGRectGetMaxX(self.leftObstacleRect) + halfW + 6.0));
            layerRect.origin.x = targetX - halfW;
        }
        if (!CGRectIsEmpty(self.rightObstacleRect) &&
            CGRectIntersectsRect(layerRect, CGRectInset(self.rightObstacleRect, -4.0, -4.0))) {
            targetX = MAX(minX, MIN(maxX, CGRectGetMinX(self.rightObstacleRect) - halfW - 6.0));
            layerRect.origin.x = targetX - halfW;
        }
        if (!CGRectIsEmpty(self.wasdObstacleRect) &&
            CGRectIntersectsRect(layerRect, CGRectInset(self.wasdObstacleRect, -4.0, -4.0))) {
            CGFloat pushRight = CGRectGetMaxX(self.wasdObstacleRect) + halfW + 8.0;
            if (pushRight <= maxX) {
                targetX = pushRight;
            }
        }

        layer.position = CGPointMake(targetX + memberOffset.x, targetY + memberOffset.y);
        layer.transform = CATransform3DMakeScale(scale, scale, 1.0);
        layer.opacity = opacity;
    }
    [CATransaction commit];
}

- (void)setTopReservedHeight:(CGFloat)topReservedHeight {
    if (fabs(_topReservedHeight - topReservedHeight) < 0.5) return;
    _topReservedHeight = MAX(0.0, topReservedHeight);
    [self setNeedsLayout];
    [self reapplyLayout];
}

- (void)setBottomReservedHeight:(CGFloat)bottomReservedHeight {
    if (fabs(_bottomReservedHeight - bottomReservedHeight) < 0.5) return;
    _bottomReservedHeight = bottomReservedHeight;
    [self reapplyLayout];
}

- (void)setLeftObstacleRect:(CGRect)leftObstacleRect {
    if (CGRectEqualToRect(_leftObstacleRect, leftObstacleRect)) return;
    _leftObstacleRect = leftObstacleRect;
    [self reapplyLayout];
}

- (void)setRightObstacleRect:(CGRect)rightObstacleRect {
    if (CGRectEqualToRect(_rightObstacleRect, rightObstacleRect)) return;
    _rightObstacleRect = rightObstacleRect;
    [self reapplyLayout];
}

- (void)setWasdObstacleRect:(CGRect)wasdObstacleRect {
    if (CGRectEqualToRect(_wasdObstacleRect, wasdObstacleRect)) return;
    _wasdObstacleRect = wasdObstacleRect;
    [self reapplyLayout];
}

+ (CGPoint)effectiveCenterForLayer:(nullable CALayer *)layer fallback:(CGPoint)fallback {
    if (!layer || !layer.superlayer || CGRectIsEmpty(layer.bounds)) {
        return fallback;
    }
    return layer.position;
}

+ (CGFloat)effectiveRadiusForLayer:(nullable CALayer *)layer fallback:(CGFloat)fallback {
    if (!layer || !layer.superlayer || layer.frame.size.width <= 1.0) {
        return MAX(1.0, fallback);
    }
    return MAX(1.0, layer.frame.size.width * 0.5);
}

+ (void)placeStickLayer:(nullable CALayer *)stickLayer atCenter:(CGPoint)center innerSize:(CGFloat)innerSize {
    if (!stickLayer) return;
    if (CGRectIsEmpty(stickLayer.bounds) && innerSize > 0) {
        stickLayer.bounds = CGRectMake(0, 0, innerSize, innerSize);
    }
    stickLayer.position = center;
}

- (void)setEditing:(BOOL)editing animated:(BOOL)animated {
    _editing = editing;
    self.userInteractionEnabled = editing;
    self.backgroundColor = editing ? [UIColor colorWithWhite:0 alpha:0.22] : UIColor.clearColor;
    if (editing) {
        _config = [PLGamepadLayoutConfig loadForLandscape:[self isLandscape]];
        [self syncControlsFromConfig];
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
        if (_config.preset != PLGamepadLayoutPresetCustom) {
            _config.preset = PLGamepadLayoutPresetCustom;
            _presetControl.selectedSegmentIndex = UISegmentedControlNoSegment;
            if (self.onPresetChanged) {
                self.onPresetChanged(PLGamepadLayoutPresetCustom);
            }
        }
        [self reapplyLayout];
    } else if (pan.state == UIGestureRecognizerStateEnded || pan.state == UIGestureRecognizerStateCancelled) {
        [_config saveForLandscape:[self isLandscape]];
    }
}

- (void)scaleChanged:(UISlider *)slider {
    _config.scale = slider.value;
    if (_config.preset != PLGamepadLayoutPresetCustom) {
        _config.preset = PLGamepadLayoutPresetCustom;
        _presetControl.selectedSegmentIndex = UISegmentedControlNoSegment;
        if (self.onPresetChanged) {
            self.onPresetChanged(PLGamepadLayoutPresetCustom);
        }
    }
    [self reapplyLayout];
    [_config saveForLandscape:[self isLandscape]];
}

- (void)opacityChanged:(UISlider *)slider {
    _config.opacity = slider.value;
    [self reapplyLayout];
    [_config saveForLandscape:[self isLandscape]];
}

- (PLGamepadLayoutPreset)activePreset {
    return _config.preset;
}

- (void)syncControlsFromConfig {
    _scaleSlider.value = (float)_config.scale;
    _opacitySlider.value = (float)_config.opacity;
    _presetControl.selectedSegmentIndex = (_config.preset >= 0 && _config.preset < 3) ? _config.preset : UISegmentedControlNoSegment;
}

- (void)applyPreset:(PLGamepadLayoutPreset)preset {
    [_config applyPreset:preset];
    [_config saveForLandscape:[self isLandscape]];
    [self syncControlsFromConfig];
    [self reapplyLayout];
    if (self.onPresetChanged) {
        self.onPresetChanged(preset);
    }
}

- (void)presetSegmentChanged:(UISegmentedControl *)seg {
    if (seg.selectedSegmentIndex >= 0 && seg.selectedSegmentIndex < 3) {
        [self applyPreset:(PLGamepadLayoutPreset)seg.selectedSegmentIndex];
    }
}

- (void)resetCurrentOrientationLayout {
    BOOL landscape = [self isLandscape];
    [PLGamepadLayoutConfig resetForLandscape:landscape];
    _config = [PLGamepadLayoutConfig defaultConfig];
    [self syncControlsFromConfig];
    [self reapplyLayout];
}

- (void)doneTapped {
    [self setEditing:NO animated:YES];
}

@end
