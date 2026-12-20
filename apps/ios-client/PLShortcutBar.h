#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

@interface PLShortcutChordItem : NSObject
@property (nonatomic, copy) NSString *chordId;
@property (nonatomic, copy) NSString *label;
@property (nonatomic, assign) NSInteger keyCode;   // Windows VK code
@property (nonatomic, assign) NSInteger modifiers; // 1=Shift, 2=Ctrl, 4=Alt, 8=Win
@property (nonatomic, assign) BOOL builtIn;

+ (instancetype)builtInWithLabel:(NSString *)label keyCode:(NSInteger)keyCode modifiers:(NSInteger)modifiers;
+ (instancetype)customWithLabel:(NSString *)label keyCode:(NSInteger)keyCode modifiers:(NSInteger)modifiers;
- (NSDictionary *)toDictionary;
+ (nullable instancetype)fromDictionary:(NSDictionary *)dict;
@end

/// Collapsible, vertically draggable bottom shortcut bar with sticky modifier
/// chips (Ctrl / Alt / Shift / Win), built-in quick chords, and user-defined
/// custom shortcuts persisted in NSUserDefaults.
@interface PLShortcutBarView : UIView

@property (nonatomic, weak, nullable) UIViewController *presenter;
@property (nonatomic, assign, readonly) BOOL collapsed;
/// Vertical height currently occupied at the bottom of the screen (0 when collapsed/hidden),
/// used by PLGamepadLayout to avoid overlap.
@property (nonatomic, assign, readonly) CGFloat occupiedBottomHeight;

@property (nonatomic, copy, nullable) void (^onSendChord)(short vkCode, char modifiers);
@property (nonatomic, copy, nullable) void (^onLayoutChanged)(void);

- (void)setCollapsed:(BOOL)collapsed animated:(BOOL)animated;
- (void)releaseStickyModifiers;
- (void)openAddShortcutEditor;

@end

NS_ASSUME_NONNULL_END
