#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

@interface PLVirtualWasdConfig : NSObject
@property (nonatomic, assign) BOOL visible;
@property (nonatomic, assign) CGFloat centerX; // Normalized 0.0..1.0 within container width
@property (nonatomic, assign) CGFloat centerY; // Normalized 0.0..1.0 within container height
@property (nonatomic, assign) CGFloat scale;   // 0.7..1.6
@property (nonatomic, assign) CGFloat opacity; // 0.25..1.0

+ (instancetype)defaultConfig;
+ (instancetype)loadConfig;
- (void)save;
- (void)saveForLandscape:(BOOL)landscape;
- (void)resetToDefaults;
@end

/// Honor of Kings (王者荣耀) style translucent virtual WASD joystick overlay.
/// Sends Windows VK codes (W=0x57, A=0x41, S=0x53, D=0x44) via onKeyEvent.
/// Touches outside the joystick pad (and outside the edit toolbar while editing)
/// pass straight through to underlying views.
@interface PLVirtualWasdView : UIView

@property (nonatomic, strong, readonly) PLVirtualWasdConfig *config;
@property (nonatomic, assign) BOOL editing;
@property (nonatomic, assign) CGFloat topReservedHeight;
@property (nonatomic, assign) CGFloat bottomReservedHeight;
@property (nonatomic, assign) CGRect leftObstacleRect;
@property (nonatomic, copy, nullable) void (^onKeyEvent)(short vkCode, BOOL pressed);
@property (nonatomic, copy, nullable) void (^onEditFinished)(void);

- (void)applyConfig;
- (void)releaseAllKeys;
- (void)setEditing:(BOOL)editing animated:(BOOL)animated;
- (BOOL)containsTouchPoint:(CGPoint)point;

@end

NS_ASSUME_NONNULL_END
