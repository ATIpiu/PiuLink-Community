#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

@interface PLCustomScreenButton : NSObject
@property (nonatomic, copy) NSString *buttonId;
@property (nonatomic, copy) NSString *label;
@property (nonatomic, assign) NSInteger keyCode;   // Windows VK code
@property (nonatomic, assign) NSInteger modifiers; // 1=Shift, 2=Ctrl, 4=Alt, 8=Win
@property (nonatomic, assign) CGFloat centerX;     // Normalized 0.0..1.0
@property (nonatomic, assign) CGFloat centerY;     // Normalized 0.0..1.0
@property (nonatomic, assign) CGFloat size;        // Diameter/side in pt (44..120)
@property (nonatomic, assign) CGFloat opacity;     // 0.25..1.0

+ (instancetype)buttonWithLabel:(NSString *)label keyCode:(NSInteger)keyCode modifiers:(NSInteger)modifiers;
- (NSDictionary *)toDictionary;
+ (nullable instancetype)fromDictionary:(NSDictionary *)dict;
@end

/// Free-floating custom screen buttons overlay for iPad & iPhone (Ticket #66).
/// - Pass-through hitTest: outside active buttons (and edit toolbar while editing).
/// - multipleTouchEnabled = YES; exclusiveTouch = NO; so simultaneous button press
///   + 3D camera look (_gameLookOverlay) or virtual WASD works seamlessly.
/// - Normalized [0..1] coordinates persisted in NSUserDefaults.
@interface PLCustomButtonsOverlayView : UIView

@property (nonatomic, weak, nullable) UIViewController *presenter;
@property (nonatomic, assign) BOOL buttonsVisible;
@property (nonatomic, assign, readonly) BOOL editing;
@property (nonatomic, assign, readonly) NSUInteger buttonCount;

@property (nonatomic, copy, nullable) void (^onKeyEvent)(short vkCode, char modifiers, BOOL pressed);
@property (nonatomic, copy, nullable) void (^onChordTap)(short vkCode, char modifiers);
@property (nonatomic, copy, nullable) void (^onEditFinished)(void);

- (void)setEditing:(BOOL)editing animated:(BOOL)animated;
- (void)releaseAllKeys;
- (void)openAddButtonEditor;
- (nullable NSString *)exportButtonsJSONString;
- (BOOL)importButtonsJSONString:(NSString *)jsonString error:(NSError * _Nullable * _Nullable)error;
- (void)saveCurrentAsPresetNamed:(NSString *)name;
- (BOOL)applyPresetWithId:(NSString *)presetId;

@end

NS_ASSUME_NONNULL_END
