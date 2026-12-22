#import <UIKit/UIKit.h>

NS_ASSUME_NONNULL_BEGIN

@interface PLStreamGesturesGuideViewController : UIViewController
@property (nonatomic, assign) BOOL absoluteTouchMode;
+ (void)presentFrom:(UIViewController *)presenter absoluteTouch:(BOOL)absoluteTouch;
@end

NS_ASSUME_NONNULL_END
