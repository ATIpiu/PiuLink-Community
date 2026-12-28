#import <UIKit/UIKit.h>
#import "PLMobileBridge.h"
@class TemporaryHost;
typedef void (^PLDeviceAccessAnswer)(NSString *password, BOOL requestApproval, BOOL cancelled);
typedef void (^PLDeviceAccessChallenge)(NSString *detail, PLDeviceAccessAnswer answer);

@interface PLDeviceAccess : NSObject
+ (BOOL)isPresentationLink:(NSString *)text;
+ (NSString *)marker:(TemporaryHost *)host;
+ (BOOL)requiredForHost:(TemporaryHost *)host;
+ (BOOL)hasConfirmedProtectedIdentityForHost:(TemporaryHost *)host;
+ (BOOL)isReauthRequiredStatus:(NSString *)status;
+ (void)clearPermitForHostID:(NSString *)hostID;
+ (void)setPendingPassword:(nullable NSString *)password forHostId:(nullable NSString *)hostId;
+ (nullable NSString *)consumePendingPasswordForHostId:(nullable NSString *)hostId;
+ (void)saveRememberedPassword:(nullable NSString *)password forHostID:(nullable NSString *)hostID;
+ (nullable NSString *)rememberedPasswordForHostID:(nullable NSString *)hostID;
+ (void)clearRememberedPasswordForHostID:(nullable NSString *)hostID;
+ (void)setPendingRememberPassword:(nullable NSString *)password forHostID:(nullable NSString *)hostID;
+ (nullable NSString *)consumePendingRememberPasswordForHostID:(nullable NSString *)hostID;
+ (NSString *)clearWarmAuthRejectionForHostID:(NSString *)hostID;
+ (void)warmPermitForHost:(TemporaryHost *)host;
+ (MobileAccessGrant *)takeWarmedPermitForHostID:(NSString *)hostID address:(NSString *)address timeoutMs:(int64_t)timeoutMs;
+ (NSString *)awaitWarmAuthRejectionForHostID:(NSString *)hostID address:(NSString *)address timeoutMs:(int64_t)timeoutMs;
+ (void)authorizeHost:(TemporaryHost *)host from:(UIViewController *)presenter
           completion:(void (^)(MobileAccessGrant *grant))completion;
+ (void)authorizeHost:(TemporaryHost *)host from:(UIViewController *)presenter
            challenge:(PLDeviceAccessChallenge)challenge attempt:(NSProgress *)attempt
           completion:(void (^)(MobileAccessGrant *grant))completion;
@end
