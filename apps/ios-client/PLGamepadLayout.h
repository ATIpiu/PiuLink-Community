#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

@interface PLGamepadLayoutConfig : NSObject
@property (nonatomic, assign) CGFloat offsetX; // Normalized -0.25..0.25
@property (nonatomic, assign) CGFloat offsetY; // Normalized -0.35..0.25
@property (nonatomic, assign) CGFloat scale;   // 0.65..1.45
@property (nonatomic, assign) CGFloat opacity; // 0.20..1.0

+ (instancetype)defaultConfig;
+ (instancetype)loadForLandscape:(BOOL)landscape;
- (void)saveForLandscape:(BOOL)landscape;
+ (void)resetForLandscape:(BOOL)landscape;
@end

/// Manages OnScreenControls safe-area positioning, rotation recalculation,
/// shortcut-bar avoidance, and interactive Edit Gamepad Layout mode.
@interface PLGamepadLayoutOverlayView : UIView

@property (nonatomic, weak, nullable) UIView *targetStreamView;
@property (nonatomic, assign, readonly) BOOL editing;
@property (nonatomic, assign) CGFloat bottomReservedHeight;
@property (nonatomic, copy, nullable) void (^onEditFinished)(void);

- (void)reapplyLayout;
- (void)setEditing:(BOOL)editing animated:(BOOL)animated;
- (void)resetCurrentOrientationLayout;

@end

NS_ASSUME_NONNULL_END
