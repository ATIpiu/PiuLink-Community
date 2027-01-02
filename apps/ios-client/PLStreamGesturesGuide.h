#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

// Page sheets do not necessarily trigger viewDidAppear on the underlying player.
@interface PLStreamPanelNavigationController : UINavigationController
@property(nonatomic, copy, nullable) void (^onPanelDismissed)(void);
@end

@interface PLStreamGesturesGuideViewController : UIViewController
@property (nonatomic, assign) BOOL absoluteTouchMode;
+ (void)presentFrom:(UIViewController *)presenter absoluteTouch:(BOOL)absoluteTouch;
@end

NS_ASSUME_NONNULL_END
