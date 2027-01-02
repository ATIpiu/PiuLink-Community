#import <Foundation/Foundation.h>
#include <stdint.h>

@protocol MobileDeviceSigner <NSObject>
- (NSData *)publicKey:(NSError **)error;
- (NSData *)sign:(NSData *)message error:(NSError **)error;
@end

@interface MobileSession : NSObject
- (BOOL)alive;
- (uint16_t)fileTransferPort;
- (NSString *)localAddressForTCPPort:(uint16_t)port;
- (void)stop;
@end

BOOL PLTunnelLoopback(NSString *host);
uint16_t PLTunnelHTTPSPort(NSString *host, uint16_t httpPort, uint16_t fallback);
int PLTunnelMediaPorts(const char *address, uint16_t *rtsp, uint16_t *audio, uint16_t *video, uint16_t *control);

@interface MobileAccessInvite : NSObject
@property (nonatomic, copy) NSString *hostID;
@property (nonatomic, copy) NSString *hostKey;
@property (nonatomic, copy) NSString *secret;
@property (nonatomic, copy) NSString *hints;
@property (nonatomic) BOOL lanOnly;
@end

@interface MobileAccessGrant : NSObject
@property (nonatomic, copy) NSString *status;
@property (nonatomic, copy) NSData *certificate;
@property (nonatomic, copy) NSString *permit;
@property (nonatomic, copy) NSString *gameStreamRoute;
@property (nonatomic) uint16_t companionPort, gameStreamHTTPSPort;
@end

@interface MobileHostDisplay : NSObject
@property (nonatomic, copy) NSString *deviceID;
@property (nonatomic, copy) NSString *name;
@property (nonatomic) NSInteger width;
@property (nonatomic) NSInteger height;
@property (nonatomic) double refreshRate;
@property (nonatomic) BOOL isPrimary;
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

@interface PLLiveMacOutput : NSObject
@property (nonatomic, copy, readonly) NSString *key;
@property (nonatomic, copy, readonly) NSString *name;
@property (nonatomic, readonly, getter=isCurrent) BOOL current;
@end

@interface PLWindowsSuperScreenState : NSObject
@property (nonatomic, readonly, getter=isEnabled) BOOL enabled;
@property (nonatomic, readonly) BOOL superScreenAvailable;
@property (nonatomic, copy, readonly) NSString *displayName;
@property (nonatomic, copy, readonly) NSString *outputKey;
@property (nonatomic, readonly) NSInteger width, height, frameRate;
@property (nonatomic, copy, readonly) NSDictionary *physicalDesktop;
@property (nonatomic, readonly) BOOL virtualExtensionAvailable;
@property (nonatomic, readonly) BOOL virtualExtensionActive;
@property (nonatomic, readonly) BOOL virtualExtensionCapture;
@end

@interface PLRemoteFileRoot : NSObject
@property (nonatomic, copy, readonly) NSString *label;
@property (nonatomic, copy, readonly) NSString *path;
@property (nonatomic, copy, readonly) NSString *kind;
@end

@interface PLRemoteFileEntry : NSObject
@property (nonatomic, copy, readonly) NSString *name;
@property (nonatomic, copy, readonly) NSString *path;
@property (nonatomic, readonly) BOOL isDirectory;
@property (nonatomic, readonly) uint64_t size;
@property (nonatomic, readonly) uint64_t modifiedMs;
@end

@interface PLRemoteDirectoryListing : NSObject
@property (nonatomic, copy, readonly) NSString *path;
@property (nonatomic, copy, readonly) NSString *parent;
@property (nonatomic, copy, readonly) NSArray<PLRemoteFileEntry *> *entries;
@property (nonatomic, readonly) BOOL truncated;
@end

@interface PLRemoteFileBrowser : NSObject
- (instancetype)initWithAddress:(NSString *)address port:(uint16_t)port pin:(NSString *)pin
    certificate:(NSData *)certificate key:(NSData *)key;
- (NSArray<PLRemoteFileRoot *> *)listRoots:(NSError **)error;
- (PLRemoteDirectoryListing *)listDirectory:(NSString *)remotePath error:(NSError **)error;
- (BOOL)downloadRemoteFile:(NSString *)remotePath
                    toPath:(NSString *)localPath
                  progress:(NSProgress *)progress
                  onUpdate:(void (^)(uint64_t received, uint64_t total))onUpdate
                     error:(NSError **)error;
@end

@interface PLLiveMacDisplays : NSObject
- (instancetype)initWithAddress:(NSString *)address port:(uint16_t)port pin:(NSString *)pin
    certificate:(NSData *)certificate key:(NSData *)key session:(NSString *)session;
- (NSArray<PLLiveMacOutput *> *)read:(NSError **)error;
- (NSArray<PLLiveMacOutput *> *)capture:(NSString *)key from:(NSString *)current error:(NSError **)error;
- (PLWindowsSuperScreenState *)windowsSuperScreen:(NSError **)error;
- (PLWindowsSuperScreenState *)switchWindowsSuperScreen:(BOOL)enabled error:(NSError **)error;
- (PLWindowsSuperScreenState *)switchWindowsVirtualExtension:(BOOL)enabled error:(NSError **)error;
- (PLWindowsSuperScreenState *)resizeWindowsPhysicalDisplay:(NSString *)output
    mode:(NSDictionary *)mode error:(NSError **)error;
- (PLWindowsSuperScreenState *)changeWindowsStreamFrameRate:(NSInteger)fps
    output:(NSString *)output error:(NSError **)error;
- (BOOL)queryTextInputFocus:(NSError **)error;
@end

MobileSession *MobileStartInvite(NSString *link, NSData *certificate, NSData *key, NSData *pin, NSError **error);
MobileAccessInvite *MobileParseAccessInvite(NSString *link, NSError **error);
NSString *MobileCertificatePin(NSData *certificate, NSError **error);
NSString *MobileReadAccessPin(NSString *host, NSError **error);
NSString *MobileReadAccessPinAt(NSString *host, uint16_t companionPort, NSError **error);
extern const uint16_t PLDefaultCompanionPort;
extern const uint16_t PLDefaultGameStreamHTTPSPort;
extern NSString *const PLMobileBridgeErrorDomain;
typedef NS_ENUM(NSInteger, PLMobileBridgeErrorCode) {
    PLMobileBridgeErrorGeneric = 1,
    PLMobileBridgeErrorDeviceAccessUnreachable = 2,
    PLMobileBridgeErrorWindowsCaptureUnidentified = 3,
};
uint16_t PLResolveCompanionPort(NSString *host, uint16_t httpsPort, NSString *expectedHostID,
    NSString *pin, NSData *certificate, NSData *key, NSError **error);
uint16_t PLExtractCompanionPortHint(NSData *serverInfo, NSString *expectedHostID);
uint16_t PLResolveEnrollmentCompanionPort(NSString *host, uint16_t httpsPort, NSString *expectedHostID,
    NSString *pin, NSData *certificate, NSData *key, uint16_t sameHostHint, NSError **error);
@interface PLAuthorizeCancelToken : NSObject
- (void)cancel;
@property (nonatomic, readonly, getter=isCancelled) BOOL cancelled;
@end

MobileAccessGrant *MobileAuthorizeDevice(NSString *host, uint16_t companionPort, NSString *pin, NSData *certificate, NSData *key,
    id<MobileDeviceSigner> signer, NSString *name, NSString *password, NSString *secret, BOOL once, NSError **error);
MobileAccessGrant *MobileAuthorizeDeviceCancellable(NSString *host, uint16_t companionPort, NSString *pin, NSData *certificate, NSData *key,
    id<MobileDeviceSigner> signer, NSString *name, NSString *password, NSString *secret, BOOL once,
    PLAuthorizeCancelToken *cancelToken, NSError **error);
MobileDisplayInventory *MobileReadDisplayInventory(NSString *host, uint16_t companionPort, NSString *pin, NSData *certificate,
    NSData *key, NSError **error);
BOOL MobilePrepareDesktopOnDisplay(NSString *host, uint16_t companionPort, NSString *pin, NSData *certificate, NSData *key,
    NSString *permit, NSString *requestID, NSString *displayID, BOOL exclusive, NSError **error);
BOOL MobileAbortDesktop(NSString *host, uint16_t companionPort, NSString *pin, NSData *certificate, NSData *key, NSString *requestID, NSError **error);
NSString *MobileCheckUpdate(NSString *channel, NSString *installed, NSError **error);
NSString *MobilePrepareConfirmedUpdate(NSString *channel, NSString *installed, NSString *cache, NSString *seed,
    NSString *version, NSString *sha256, NSError **error);
