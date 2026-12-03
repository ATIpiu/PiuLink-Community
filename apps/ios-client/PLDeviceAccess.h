#import <UIKit/UIKit.h>
#import "PLMobileBridge.h"
@class TemporaryHost;

@interface PLDeviceAccess : NSObject
+ (BOOL)isPresentationLink:(NSString *)text;
+ (BOOL)requiredForHost:(TemporaryHost *)host;
+ (BOOL)hasConfirmedProtectedIdentityForHost:(TemporaryHost *)host;
+ (void)authorizeHost:(TemporaryHost *)host from:(UIViewController *)presenter
           completion:(void (^)(MobileAccessGrant *grant))completion;
@end
