#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

typedef NS_ENUM(NSInteger, PLCameraLookPadMode) {
    PLCameraLookPadModeFreeLook  = 0, // 自由视角 (FPS/TPS raw mouse move)
    PLCameraLookPadModeRightDrag = 1, // 右键旋转 (MMO hold RMB while swiping)
    PLCameraLookPadModeLeftDrag  = 2, // 左键旋转 (hold LMB while swiping)
};

@interface PLCameraLookPadConfig : NSObject
@property (nonatomic, assign) BOOL enabled;
@property (nonatomic, assign) PLCameraLookPadMode mode;
@property (nonatomic, assign) CGFloat sensitivity; // 0.3..3.0 (default 1.2)
@property (nonatomic, assign) BOOL invertX;
@property (nonatomic, assign) BOOL invertY;
@property (nonatomic, assign) CGFloat centerX;     // Normalized 0.05..0.95 (default 0.75, right half)
@property (nonatomic, assign) CGFloat centerY;     // Normalized 0.08..0.92 (default 0.50)
@property (nonatomic, assign) CGFloat widthRatio;  // Normalized 0.20..0.85 (default 0.48)
@property (nonatomic, assign) CGFloat heightRatio; // Normalized 0.20..0.95 (default 0.86)
@property (nonatomic, assign) CGFloat opacity;     // 0.0..1.0 (default 0.18)

+ (instancetype)defaultConfig;
+ (instancetype)loadConfig;
- (void)save;
- (void)resetToDefaults;
- (NSDictionary *)toDictionary;
+ (instancetype)fromDictionary:(nullable NSDictionary *)dict;
+ (NSString *)labelForMode:(PLCameraLookPadMode)mode;
@end

@interface PLCustomScreenButton : NSObject
@property (nonatomic, copy) NSString *buttonId;
@property (nonatomic, copy) NSString *label;
@property (nonatomic, assign) NSInteger keyCode;   // Windows VK code (0x01=LMB, 0x02=RMB, 0x04=MMB)
@property (nonatomic, assign) NSInteger modifiers; // 1=Shift, 2=Ctrl, 4=Alt, 8=Win
@property (nonatomic, assign) CGFloat centerX;     // Normalized 0.0..1.0
@property (nonatomic, assign) CGFloat centerY;     // Normalized 0.0..1.0
@property (nonatomic, assign) CGFloat size;        // Diameter/side in pt (44..120)
@property (nonatomic, assign) CGFloat opacity;     // 0.25..1.0

+ (instancetype)buttonWithLabel:(NSString *)label keyCode:(NSInteger)keyCode modifiers:(NSInteger)modifiers;
- (NSDictionary *)toDictionary;
+ (nullable instancetype)fromDictionary:(NSDictionary *)dict;
@end

@interface PLGameKeybindPreset : NSObject
@property (nonatomic, copy) NSString *presetId;
@property (nonatomic, copy) NSString *name;
@property (nonatomic, copy) NSString *subtitle;
@property (nonatomic, assign) PLCameraLookPadMode lookMode;
@property (nonatomic, assign) CGFloat lookSensitivity;
@property (nonatomic, copy) NSArray<PLCustomScreenButton *> *buttons;

+ (NSArray<PLGameKeybindPreset *> *)builtInPresets;
@end

/// Free-floating custom screen buttons + UU-style right-half 3D camera look pad overlay.
/// - Z-order: 3D Camera Look Pad sits BELOW all custom key pads, so custom keys on the right
///   half receive taps normally while swiping open space smoothly rotates the 3D camera.
/// - Pass-through hitTest: outside active buttons, active camera look pad, and edit toolbar.
/// - multipleTouchEnabled = YES; exclusiveTouch = NO; so left thumb WASD + right thumb 3D
///   camera look + skill buttons work simultaneously.
@interface PLCustomButtonsOverlayView : UIView

@property (nonatomic, weak, nullable) UIViewController *presenter;
@property (nonatomic, assign) BOOL buttonsVisible;
@property (nonatomic, assign, readonly) BOOL editing;
@property (nonatomic, assign) CGFloat topReservedHeight;
@property (nonatomic, assign) CGFloat bottomReservedHeight;
@property (nonatomic, assign) CGRect leftObstacleRect;
@property (nonatomic, assign) CGRect rightObstacleRect;
@property (nonatomic, assign, readonly) NSUInteger buttonCount;
@property (nonatomic, strong, readonly) PLCameraLookPadConfig *cameraLookConfig;

@property (nonatomic, copy, nullable) void (^onKeyEvent)(short vkCode, char modifiers, BOOL pressed);
@property (nonatomic, copy, nullable) void (^onChordTap)(short vkCode, char modifiers);
@property (nonatomic, copy, nullable) void (^onMouseMove)(short dx, short dy);
@property (nonatomic, copy, nullable) void (^onMouseButton)(int button, BOOL pressed);
@property (nonatomic, copy, nullable) void (^onEditFinished)(void);
@property (nonatomic, copy, nullable) void (^onPresetApplied)(PLGameKeybindPreset *preset);

- (BOOL)hasActiveOverlayContent;
- (void)setEditing:(BOOL)editing animated:(BOOL)animated;
- (void)setCameraLookEnabled:(BOOL)enabled;
- (void)openCameraLookSettings;
- (void)presentPresetPicker;
- (BOOL)applyBuiltInPresetWithId:(NSString *)presetId;
- (void)releaseAllKeys;
- (void)openAddButtonEditor;
- (nullable NSString *)exportButtonsJSONString;
- (BOOL)importButtonsJSONString:(NSString *)jsonString error:(NSError * _Nullable * _Nullable)error;
- (void)saveCurrentAsPresetNamed:(NSString *)name;
- (BOOL)applyPresetWithId:(NSString *)presetId;

@end

NS_ASSUME_NONNULL_END
