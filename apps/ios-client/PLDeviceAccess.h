#import <UIKit/UIKit.h>
#import "PLMobileBridge.h"

NS_ASSUME_NONNULL_BEGIN

@class TemporaryHost;
typedef void (^PLDeviceAccessAnswer)(NSString * _Nullable password, BOOL requestApproval, BOOL cancelled);
typedef void (^PLDeviceAccessChallenge)(NSString *detail, PLDeviceAccessAnswer _Nullable answer);

@interface PLDeviceAccess : NSObject
+ (BOOL)isPresentationLink:(nullable NSString *)text;
+ (NSString *)marker:(nullable TemporaryHost *)host;
+ (BOOL)requiredForHost:(nullable TemporaryHost *)host;
+ (BOOL)hasConfirmedProtectedIdentityForHost:(nullable TemporaryHost *)host;
+ (BOOL)isReauthRequiredStatus:(nullable NSString *)status;
+ (void)clearPermitForHostID:(nullable NSString *)hostID;
+ (void)setPendingPassword:(nullable NSString *)password forHostId:(nullable NSString *)hostId;
+ (nullable NSString *)consumePendingPasswordForHostId:(nullable NSString *)hostId;
+ (void)saveRememberedPassword:(nullable NSString *)password forHostID:(nullable NSString *)hostID;
+ (nullable NSString *)rememberedPasswordForHostID:(nullable NSString *)hostID;
+ (void)clearRememberedPasswordForHostID:(nullable NSString *)hostID;
+ (void)setPendingRememberPassword:(nullable NSString *)password forHostID:(nullable NSString *)hostID;
+ (nullable NSString *)consumePendingRememberPasswordForHostID:(nullable NSString *)hostID;
+ (void)setSessionReconnectPassword:(nullable NSString *)password forHostID:(nullable NSString *)hostID;
+ (BOOL)activateSessionReconnectForHostID:(nullable NSString *)hostID;
+ (void)clearSessionReconnectPasswordForHostID:(nullable NSString *)hostID;
+ (nullable NSString *)clearWarmAuthRejectionForHostID:(nullable NSString *)hostID;
+ (void)warmPermitForHost:(nullable TemporaryHost *)host;
+ (nullable MobileAccessGrant *)takeWarmedPermitForHostID:(nullable NSString *)hostID address:(nullable NSString *)address timeoutMs:(int64_t)timeoutMs;
+ (nullable NSString *)awaitWarmAuthRejectionForHostID:(nullable NSString *)hostID address:(nullable NSString *)address timeoutMs:(int64_t)timeoutMs;
+ (void)authorizeHost:(TemporaryHost *)host from:(nullable UIViewController *)presenter
           completion:(void (^)(MobileAccessGrant * _Nullable grant))completion;
+ (void)authorizeHost:(TemporaryHost *)host from:(nullable UIViewController *)presenter
            challenge:(nullable PLDeviceAccessChallenge)challenge attempt:(nullable NSProgress *)attempt
           completion:(void (^)(MobileAccessGrant * _Nullable grant))completion;
@end

NS_ASSUME_NONNULL_END
