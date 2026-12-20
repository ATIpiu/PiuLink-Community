#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

/// Interactive touch gestures & stream controls guide modal accessible from
/// both Stream Menu (输入 tab) and App Settings.
@interface PLGesturesGuideViewController : UITableViewController
+ (void)presentFrom:(UIViewController *)presenter;
@end

NS_ASSUME_NONNULL_END
