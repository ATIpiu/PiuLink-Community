#import "PLMobileBridge.h"

#include <stdint.h>
#include <string.h>

// Rust owns the session and every returned CString. Calls retaining no pointers take
// immutable NSData/NSString inputs that are kept alive for the duration of the call.
typedef struct PLMobileSession PLMobileSession;
typedef int (*PLDeviceSignature)(void *, const uint8_t *, size_t, uint8_t *, size_t, size_t *);

extern PLMobileSession *pl_tunnel_start_invite(const char *, const uint8_t *, size_t,
    const uint8_t *, size_t, const uint8_t *, size_t, char **);
extern int pl_tunnel_alive(const PLMobileSession *);
extern void pl_tunnel_stop(PLMobileSession *);
extern void pl_tunnel_free_string(char *);
extern char *pl_mobile_parse_access_invite(const char *, char **);
extern char *pl_mobile_certificate_pin(const uint8_t *, size_t, char **);
extern char *pl_mobile_read_access_pin(const char *, char **);
extern char *pl_mobile_authorize_device(const char *, const char *, const uint8_t *, size_t,
    const uint8_t *, size_t, const uint8_t *, size_t, PLDeviceSignature, void *,
    const char *, const char *, const char *, int, char **);
extern char *pl_mobile_read_display_inventory(const char *, const char *, const uint8_t *, size_t,
    const uint8_t *, size_t, char **);
extern int pl_mobile_prepare_desktop_on_display(const char *, const char *, const uint8_t *, size_t,
    const uint8_t *, size_t, const char *, const char *, const char *, int, char **);
extern int pl_mobile_abort_desktop(const char *, const char *, const uint8_t *, size_t,
    const uint8_t *, size_t, const char *, char **);
extern char *pl_mobile_check_update(const char *, const char *, char **);
extern char *pl_mobile_prepare_update(const char *, const char *, const char *, const char *, char **);

static NSString *PLTakeRustString(char *raw) {
    if (!raw) return nil;
    NSString *text = [NSString stringWithUTF8String:raw];
    pl_tunnel_free_string(raw);
    return text;
}

static void PLFinishCall(char *rawError, BOOL success, NSError **error) {
    NSString *text = PLTakeRustString(rawError);
    if (!success && error) {
        *error = [NSError errorWithDomain:@"PiuLinkRust" code:1 userInfo:@{
            NSLocalizedDescriptionKey: text ?: @"PiuLink could not complete the request."
        }];
    }
}

static NSString *PLTakeReply(char *raw, char *rawError, NSError **error) {
    NSString *reply = PLTakeRustString(raw);
    PLFinishCall(rawError, reply != nil, error);
    return reply;
}

static NSDictionary *PLReplyObject(char *raw, char *rawError, NSError **error) {
    NSString *reply = PLTakeReply(raw, rawError, error);
    if (!reply) return nil;
    id value = [NSJSONSerialization JSONObjectWithData:[reply dataUsingEncoding:NSUTF8StringEncoding]
        options:0 error:error];
    if ([value isKindOfClass:NSDictionary.class]) return value;
    if (value) PLFinishCall(NULL, NO, error);
    return nil;
}

@interface MobileSession ()
- (instancetype)initWithSession:(PLMobileSession *)session;
@end

@implementation MobileSession {
    PLMobileSession *_session;
}
- (instancetype)initWithSession:(PLMobileSession *)session {
    self = [super init];
    if (self) _session = session;
    return self;
}
- (BOOL)alive {
    @synchronized (self) { return pl_tunnel_alive(_session) != 0; }
}
- (void)stop {
    @synchronized (self) {
        PLMobileSession *session = _session;
        _session = NULL;
        if (session) pl_tunnel_stop(session);
    }
}
- (void)dealloc {
    if (_session) pl_tunnel_stop(_session);
}
@end

@implementation MobileAccessInvite
@end
@implementation MobileAccessGrant
@end
@implementation MobileHostDisplay
@end

@interface MobileDisplayInventory ()
@property (nonatomic, copy) NSArray<MobileHostDisplay *> *displays;
@end

@implementation MobileDisplayInventory
- (NSInteger)count { return self.displays.count; }
- (MobileHostDisplay *)displayAt:(NSInteger)index {
    return index >= 0 && index < self.count ? self.displays[index] : nil;
}
- (MobileHostDisplay *)displayWithID:(NSString *)deviceID {
    for (MobileHostDisplay *display in self.displays) {
        if ([display.deviceID isEqualToString:deviceID]) return display;
    }
    return nil;
}
@end

MobileSession *MobileStartInvite(NSString *link, NSData *certificate, NSData *key, NSData *pin, NSError **error) {
    char *rawError = NULL;
    PLMobileSession *session = pl_tunnel_start_invite(link.UTF8String, certificate.bytes, certificate.length,
        key.bytes, key.length, pin.bytes, pin.length, &rawError);
    PLFinishCall(rawError, session != NULL, error);
    return session ? [[MobileSession alloc] initWithSession:session] : nil;
}

MobileAccessInvite *MobileParseAccessInvite(NSString *link, NSError **error) {
    char *rawError = NULL;
    char *raw = pl_mobile_parse_access_invite(link.UTF8String, &rawError);
    NSDictionary *result = PLReplyObject(raw, rawError, error);
    if (!result) return nil;
    MobileAccessInvite *invite = [MobileAccessInvite new];
    invite.hostID = result[@"hostId"];
    invite.hostKey = result[@"hostKey"];
    invite.secret = result[@"secret"];
    invite.hints = result[@"hints"];
    return invite;
}

NSString *MobileCertificatePin(NSData *certificate, NSError **error) {
    char *rawError = NULL;
    char *raw = pl_mobile_certificate_pin(certificate.bytes, certificate.length, &rawError);
    return PLTakeReply(raw, rawError, error);
}

NSString *MobileReadAccessPin(NSString *host, NSError **error) {
    char *rawError = NULL;
    char *raw = pl_mobile_read_access_pin(host.UTF8String, &rawError);
    return PLTakeReply(raw, rawError, error);
}

static int PLSignWithDeviceKey(void *context, const uint8_t *transcript, size_t length,
    uint8_t *signature, size_t capacity, size_t *written) {
    id<MobileDeviceSigner> signer = (__bridge id<MobileDeviceSigner>)context;
    NSData *data = [signer sign:[NSData dataWithBytes:transcript length:length] error:NULL];
    if (!data.length || data.length > capacity) return -1;
    memcpy(signature, data.bytes, data.length);
    *written = data.length;
    return 0;
}

MobileAccessGrant *MobileAuthorizeDevice(NSString *host, NSString *pin, NSData *certificate, NSData *key,
    id<MobileDeviceSigner> signer, NSString *name, NSString *password, NSString *secret, BOOL once, NSError **error) {
    NSData *publicKey = [signer publicKey:error];
    if (!publicKey.length) return nil;
    char *rawError = NULL;
    char *raw = pl_mobile_authorize_device(host.UTF8String, pin.UTF8String, certificate.bytes, certificate.length,
        key.bytes, key.length, publicKey.bytes, publicKey.length, PLSignWithDeviceKey, (__bridge void *)signer,
        name.UTF8String, password.UTF8String, secret.UTF8String, once, &rawError);
    NSDictionary *result = PLReplyObject(raw, rawError, error);
    if (!result) return nil;
    MobileAccessGrant *grant = [MobileAccessGrant new];
    grant.status = result[@"status"];
    grant.certificate = [[NSData alloc] initWithBase64EncodedString:result[@"certificate"] options:0];
    grant.permit = result[@"permit"];
    return grant;
}

MobileDisplayInventory *MobileReadDisplayInventory(NSString *host, NSString *pin, NSData *certificate,
    NSData *key, NSError **error) {
    char *rawError = NULL;
    char *raw = pl_mobile_read_display_inventory(host.UTF8String, pin.UTF8String,
        certificate.bytes, certificate.length, key.bytes, key.length, &rawError);
    NSDictionary *result = PLReplyObject(raw, rawError, error);
    if (!result) return nil;
    MobileDisplayInventory *inventory = [MobileDisplayInventory new];
    inventory.selectedDeviceID = result[@"selectedDeviceId"];
    inventory.exclusive = [result[@"exclusive"] boolValue];
    NSMutableArray<MobileHostDisplay *> *displays = [NSMutableArray new];
    for (NSDictionary *row in result[@"displays"]) {
        MobileHostDisplay *display = [MobileHostDisplay new];
        display.deviceID = row[@"deviceId"];
        display.name = row[@"name"];
        display.width = [row[@"width"] integerValue];
        display.height = [row[@"height"] integerValue];
        display.refreshRate = [row[@"refreshRate"] doubleValue];
        display.isVirtual = [row[@"isVirtual"] boolValue];
        display.managedVirtual = [row[@"managedVirtual"] boolValue];
        [displays addObject:display];
    }
    inventory.displays = displays;
    return inventory;
}

BOOL MobilePrepareDesktopOnDisplay(NSString *host, NSString *pin, NSData *certificate, NSData *key,
    NSString *permit, NSString *requestID, NSString *displayID, BOOL exclusive, NSError **error) {
    char *rawError = NULL;
    BOOL success = pl_mobile_prepare_desktop_on_display(host.UTF8String, pin.UTF8String,
        certificate.bytes, certificate.length, key.bytes, key.length, permit.UTF8String, requestID.UTF8String,
        displayID.UTF8String, exclusive, &rawError) == 0;
    PLFinishCall(rawError, success, error);
    return success;
}

BOOL MobileAbortDesktop(NSString *host, NSString *pin, NSData *certificate, NSData *key,
    NSString *requestID, NSError **error) {
    char *rawError = NULL;
    BOOL success = pl_mobile_abort_desktop(host.UTF8String, pin.UTF8String, certificate.bytes, certificate.length,
        key.bytes, key.length, requestID.UTF8String, &rawError) == 0;
    PLFinishCall(rawError, success, error);
    return success;
}

NSString *MobileCheckUpdate(NSString *channel, NSString *installed, NSError **error) {
    char *rawError = NULL;
    char *raw = pl_mobile_check_update(channel.UTF8String, installed.UTF8String, &rawError);
    return PLTakeReply(raw, rawError, error);
}

NSString *MobilePrepareUpdate(NSString *channel, NSString *installed, NSString *cache, NSString *seed, NSError **error) {
    char *rawError = NULL;
    char *raw = pl_mobile_prepare_update(channel.UTF8String, installed.UTF8String, cache.UTF8String, seed.UTF8String, &rawError);
    return PLTakeReply(raw, rawError, error);
}
