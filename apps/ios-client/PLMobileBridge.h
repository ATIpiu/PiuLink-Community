#import <Foundation/Foundation.h>

@protocol MobileDeviceSigner <NSObject>
- (NSData *)publicKey:(NSError **)error;
- (NSData *)sign:(NSData *)message error:(NSError **)error;
@end

@interface MobileSession : NSObject
- (BOOL)alive;
- (void)stop;
@end

@interface MobileAccessInvite : NSObject
@property (nonatomic, copy) NSString *hostID;
@property (nonatomic, copy) NSString *hostKey;
@property (nonatomic, copy) NSString *secret;
@property (nonatomic, copy) NSString *hints;
@end

@interface MobileAccessGrant : NSObject
@property (nonatomic, copy) NSString *status;
@property (nonatomic, copy) NSData *certificate;
@property (nonatomic, copy) NSString *permit;
@end

@interface MobileHostDisplay : NSObject
@property (nonatomic, copy) NSString *deviceID;
@property (nonatomic, copy) NSString *name;
@property (nonatomic) NSInteger width;
@property (nonatomic) NSInteger height;
@property (nonatomic) double refreshRate;
@property (nonatomic) BOOL isVirtual;
@property (nonatomic) BOOL managedVirtual;
@end

@interface MobileDisplayInventory : NSObject
@property (nonatomic, copy) NSString *selectedDeviceID;
@property (nonatomic) BOOL exclusive;
- (NSInteger)count;
- (MobileHostDisplay *)displayAt:(NSInteger)index;
- (MobileHostDisplay *)displayWithID:(NSString *)deviceID;
@end

MobileSession *MobileStartInvite(NSString *link, NSData *certificate, NSData *key, NSData *pin, NSError **error);
MobileAccessInvite *MobileParseAccessInvite(NSString *link, NSError **error);
NSString *MobileCertificatePin(NSData *certificate, NSError **error);
NSString *MobileReadAccessPin(NSString *host, NSError **error);
MobileAccessGrant *MobileAuthorizeDevice(NSString *host, NSString *pin, NSData *certificate, NSData *key,
    id<MobileDeviceSigner> signer, NSString *name, NSString *password, NSString *secret, BOOL once, NSError **error);
MobileDisplayInventory *MobileReadDisplayInventory(NSString *host, NSString *pin, NSData *certificate,
    NSData *key, NSError **error);
BOOL MobilePrepareDesktopOnDisplay(NSString *host, NSString *pin, NSData *certificate, NSData *key,
    NSString *permit, NSString *requestID, NSString *displayID, BOOL exclusive, NSError **error);
BOOL MobileAbortDesktop(NSString *host, NSString *pin, NSData *certificate, NSData *key, NSString *requestID, NSError **error);
NSString *MobileCheckUpdate(NSString *channel, NSString *installed, NSError **error);
NSString *MobilePrepareUpdate(NSString *channel, NSString *installed, NSString *cache, NSString *seed, NSError **error);
