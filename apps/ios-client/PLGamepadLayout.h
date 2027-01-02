#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

typedef NS_ENUM(NSInteger, PLGamepadLayoutPreset) {
    PLGamepadLayoutPresetCustom = -1,
    PLGamepadLayoutPresetStandard = 0,
    PLGamepadLayoutPresetCompact = 1,
    PLGamepadLayoutPresetLeftHanded = 2,
};

typedef NS_ENUM(NSInteger, PLVirtualControlKind) {
    PLVirtualControlKindGamepad = 0,
    PLVirtualControlKindKeys = 1,
};

@interface PLVirtualControlPresetRecord : NSObject
@property (nonatomic, copy) NSString *presetId;
@property (nonatomic, copy) NSString *name;
@property (nonatomic, copy) NSString *data;
- (NSDictionary *)toDictionary;
@end

/// Persistent named preset store aligned with Android VirtualControlPresetStore
/// (format: "piulink-virtual-control-preset", version: 1).
@interface PLVirtualControlPresetStore : NSObject
+ (NSArray<PLVirtualControlPresetRecord *> *)presetsForKind:(PLVirtualControlKind)kind;
+ (nullable NSString *)activePresetIdForKind:(PLVirtualControlKind)kind;
+ (void)setActivePresetId:(nullable NSString *)presetId forKind:(PLVirtualControlKind)kind;
+ (nullable PLVirtualControlPresetRecord *)activePresetForKind:(PLVirtualControlKind)kind;
+ (PLVirtualControlPresetRecord *)addOrUpdatePresetWithName:(NSString *)name
                                                       data:(NSString *)data
                                                    forKind:(PLVirtualControlKind)kind;
+ (BOOL)renamePresetWithId:(NSString *)presetId
                    toName:(NSString *)newName
                   forKind:(PLVirtualControlKind)kind;
+ (BOOL)deletePresetWithId:(NSString *)presetId forKind:(PLVirtualControlKind)kind;
+ (nullable NSString *)exportJSONStringForKind:(PLVirtualControlKind)kind
                                      presetId:(nullable NSString *)presetId;
+ (NSArray<PLVirtualControlPresetRecord *> *)importPresetsFromJSONString:(NSString *)jsonString
                                                                 forKind:(PLVirtualControlKind)kind
                                                                   error:(NSError * _Nullable * _Nullable)error;
@end

@interface PLGamepadLayoutConfig : NSObject
@property (nonatomic, assign) CGFloat offsetX; // Normalized -0.25..0.25
@property (nonatomic, assign) CGFloat offsetY; // Normalized -0.35..0.25
@property (nonatomic, assign) CGFloat scale;   // 0.65..1.45
@property (nonatomic, assign) CGFloat opacity; // 0.20..1.0
@property (nonatomic, assign) BOOL mirrorX;    // Left-handed horizontal mirror
@property (nonatomic, assign) PLGamepadLayoutPreset preset;

+ (NSArray<NSString *> *)presetNames;
+ (NSString *)nameForPreset:(PLGamepadLayoutPreset)preset;
+ (instancetype)defaultConfig;
+ (instancetype)configForPreset:(PLGamepadLayoutPreset)preset;
+ (instancetype)loadForLandscape:(BOOL)landscape;
- (void)applyPreset:(PLGamepadLayoutPreset)preset;
- (void)saveForLandscape:(BOOL)landscape;
+ (void)resetForLandscape:(BOOL)landscape;
- (NSString *)toJSONString;
+ (nullable instancetype)fromJSONString:(NSString *)jsonString;
@end

/// Manages OnScreenControls safe-area positioning, rotation recalculation,
/// shortcut-bar avoidance, presets, and interactive Edit Gamepad Layout mode.
@interface PLGamepadLayoutOverlayView : UIView

@property (nonatomic, weak, nullable) UIView *targetStreamView;
@property (nonatomic, assign, readonly) BOOL editing;
@property (nonatomic, assign) CGFloat topReservedHeight;
@property (nonatomic, assign) CGFloat bottomReservedHeight;
@property (nonatomic, assign) CGRect leftObstacleRect;
@property (nonatomic, assign) CGRect rightObstacleRect;
@property (nonatomic, assign) CGRect wasdObstacleRect;
@property (nonatomic, assign, readonly) PLGamepadLayoutPreset activePreset;
@property (nonatomic, copy, nullable) void (^onEditFinished)(void);
@property (nonatomic, copy, nullable) void (^onPresetChanged)(PLGamepadLayoutPreset preset);

- (void)reapplyLayout;
- (void)applyPreset:(PLGamepadLayoutPreset)preset;
- (void)setEditing:(BOOL)editing animated:(BOOL)animated;
- (void)resetCurrentOrientationLayout;

+ (CGPoint)effectiveCenterForLayer:(nullable CALayer *)layer fallback:(CGPoint)fallback;
+ (CGFloat)effectiveRadiusForLayer:(nullable CALayer *)layer fallback:(CGFloat)fallback;
+ (void)placeStickLayer:(nullable CALayer *)stickLayer atCenter:(CGPoint)center innerSize:(CGFloat)innerSize;

@end

NS_ASSUME_NONNULL_END
