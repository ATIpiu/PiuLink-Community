#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

@interface PLBottomShortcutBarView : UIView
@property (nonatomic, copy, nullable) void (^onSendChord)(short vk, char mods);
@property (nonatomic, weak, nullable) UIViewController *presenter;
@property (nonatomic, assign, getter=isCollapsed) BOOL collapsed;
@property (nonatomic, assign, readonly) char armedModifiers;
- (void)reloadShortcuts;
- (void)clearArmedModifiers;
- (void)setCollapsed:(BOOL)collapsed animated:(BOOL)animated;
@end

NS_ASSUME_NONNULL_END
