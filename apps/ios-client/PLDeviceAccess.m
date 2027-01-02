#import "PLDeviceAccess.h"
#import "PLDiagnostics.h"
#import "Database/TemporaryHost.h"
#import "Crypto/CryptoManager.h"
#import "Network/DiscoveryManager.h"
#import "Network/PiuLinkInvite.h"
#import "Utility/Utils.h"
#import <Security/Security.h>

#import "PLAppleDeviceKey.h"

@interface PLDeviceSigner : PLAppleDeviceKey <MobileDeviceSigner>
@end
@implementation PLDeviceSigner
@end

static NSString *PLAuthorizeExchangeSymbol(NSError *error) {
    NSString *domain = error.domain.length ? error.domain : @"unknown";
    if ([domain rangeOfString:@"^[A-Za-z0-9_.-]+$" options:NSRegularExpressionSearch].location == NSNotFound) {
        domain = @"other";
    }
    NSInteger code = error.code;
    NSString *codeToken = code < 0
        ? [NSString stringWithFormat:@"n%ld", (long)(code == NSIntegerMin ? 0 : -code)]
        : [NSString stringWithFormat:@"%ld", (long)code];
    return [NSString stringWithFormat:@"AuthorizeExchangeFailed.%@.%@", domain, codeToken];
}

static NSString *PLInviteRequiredMessage(TemporaryHost *host) {
    return host.serverCert.length
        ? @"已配对主机的邀请已过期或不可用，请在主机重新开启邀请或生成新邀请后再试。"
        : @"主机的邀请已过期或不可用，请在主机重新生成邀请后再试。";
}

static NSString *PLAuthFailureReasonForStatus(NSString *status) {
    if (!status.length) return @"rejected";
    if ([status isEqualToString:@"PasswordRejected"]) return @"password_rejected";
    if ([status isEqualToString:@"ApprovalDenied"] || [status isEqualToString:@"Declined"]) return @"host_declined";
    if ([status isEqualToString:@"InviteRequired"]) return @"invite_required";
    if ([status isEqualToString:@"LanOnlyRouteMismatch"]) return @"lan_only_mismatch";
    if ([status isEqualToString:@"ProofRejected"] ||
        [status isEqualToString:@"Revoked"] ||
        [status isEqualToString:@"HostKeyMismatch"] ||
        [status isEqualToString:@"PeerCertChanged"]) {
        return @"cert_mismatch";
    }
    if ([status isEqualToString:@"Unavailable"]) return @"offline";
    if ([status isEqualToString:@"ApprovalTimedOut"]) return @"timeout";
    if ([status isEqualToString:@"ApprovalInterrupted"]) return @"protocol";
    return @"rejected";
}

static BOOL PLIsCertMismatchFailureStatus(NSString *status) {
    return [status isEqualToString:@"ProofRejected"] ||
        [status isEqualToString:@"Revoked"] ||
        [status isEqualToString:@"HostKeyMismatch"] ||
        [status isEqualToString:@"PeerCertChanged"];
}

static BOOL PLIsCertMismatchError(NSError *error) {
    if (!error) return NO;
    NSString *desc = [NSString stringWithFormat:@"%@ %@", error.localizedDescription ?: @"", error.localizedFailureReason ?: @""].lowercaseString;
    return [desc containsString:@"cert"] ||
        [desc containsString:@"pin"] ||
        [desc containsString:@"fingerprint"] ||
        [desc containsString:@"paired_tls_required"] ||
        [desc containsString:@"handshake"] ||
        [desc containsString:@"tls"];
}

@interface PLDeviceAccess ()
@property (strong) UIViewController *presenter;
@property (strong) TemporaryHost *host;
@property (copy) NSString *address, *gameStreamRoute, *hostID, *pin, *secret, *deviceName, *lastSubmittedPassword;
@property (nonatomic) uint16_t httpsPort, companionPort, unpairedPortHint;
@property (nonatomic) BOOL retriedWithoutSecret, completed, approvalInFlight, passwordInFlight, challengeVisible;
@property (nonatomic) NSInteger wrongPasswordAttempts;
@property (strong) PLAuthorizeCancelToken *approvalCancelToken;
@property (strong) PLAuthorizeCancelToken *passwordCancelToken;
@property (copy) void (^done)(MobileAccessGrant *);
@property (copy) PLDeviceAccessChallenge challenge;
@property (strong) NSProgress *attempt;
@end

static const int64_t kPLDeviceAccessWarmupTimeoutMs = 2500;
static const NSTimeInterval kPLDeviceAccessPermitTTLSeconds = 90.0;

@implementation PLDeviceAccess

+ (NSMutableDictionary<NSString *, NSDictionary *> *)warmedPermits {
    static NSMutableDictionary<NSString *, NSDictionary *> *store = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        store = [NSMutableDictionary dictionary];
    });
    return store;
}

+ (NSMutableDictionary<NSString *, NSDictionary *> *)pendingWarmups {
    static NSMutableDictionary<NSString *, NSDictionary *> *store = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        store = [NSMutableDictionary dictionary];
    });
    return store;
}

+ (NSMutableDictionary<NSString *, NSString *> *)warmAuthRejections {
    static NSMutableDictionary<NSString *, NSString *> *store = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        store = [NSMutableDictionary dictionary];
    });
    return store;
}

+ (NSMutableDictionary<NSString *, NSDictionary *> *)pendingPasswords {
    static NSMutableDictionary<NSString *, NSDictionary *> *store = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        store = [NSMutableDictionary dictionary];
    });
    return store;
}

+ (void)setPendingPassword:(nullable NSString *)password forHostId:(nullable NSString *)hostId {
    NSString *key = hostId.length ? [self normalizedHostKey:hostId] : @"*";
    NSString *trimmed = [password isKindOfClass:NSString.class]
        ? [password stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet]
        : nil;
    @synchronized (PLDeviceAccess.class) {
        NSMutableDictionary<NSString *, NSDictionary *> *store = [self pendingPasswords];
        if (!trimmed.length) {
            if (hostId.length) {
                [store removeObjectForKey:key];
            } else {
                [store removeAllObjects];
            }
            return;
        }
        // One-shot host-bound entry with a bounded 120s TTL; clear any stale wildcard entry.
        if (![key isEqualToString:@"*"]) {
            [store removeObjectForKey:@"*"];
        }
        NSTimeInterval expires = NSProcessInfo.processInfo.systemUptime + 120.0;
        store[key] = @{
            @"password": [trimmed copy],
            @"expires": @(expires),
        };
    }
}

+ (nullable NSString *)consumePendingPasswordForHostId:(nullable NSString *)hostId {
    NSString *key = [self normalizedHostKey:hostId];
    NSTimeInterval now = NSProcessInfo.processInfo.systemUptime;
    @synchronized (PLDeviceAccess.class) {
        NSMutableDictionary<NSString *, NSDictionary *> *store = [self pendingPasswords];
        NSDictionary *entry = nil;
        if (key.length) {
            entry = store[key];
            [store removeObjectForKey:key];
        }
        if (!entry) {
            entry = store[@"*"];
            [store removeObjectForKey:@"*"];
        }
        if (!entry) return nil;
        if (now > [entry[@"expires"] doubleValue]) return nil;
        NSString *pwd = entry[@"password"];
        return ([pwd isKindOfClass:NSString.class] && pwd.length > 0) ? pwd : nil;
    }
}

static NSString * const PLRememberedPasswordService = @"com.atipiu.piulink.remembered-access-password";

+ (NSMutableDictionary<NSString *, NSString *> *)pendingRememberedPasswords {
    static NSMutableDictionary<NSString *, NSString *> *store = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        store = [NSMutableDictionary dictionary];
    });
    return store;
}

+ (void)setPendingRememberPassword:(nullable NSString *)password forHostID:(nullable NSString *)hostID {
    NSString *key = [self normalizedHostKey:hostID];
    if (!key.length) return;
    NSString *trimmed = [password isKindOfClass:NSString.class]
        ? [password stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet]
        : nil;
    @synchronized (PLDeviceAccess.class) {
        NSMutableDictionary<NSString *, NSString *> *store = [self pendingRememberedPasswords];
        if (trimmed.length > 0 && trimmed.length <= 128) {
            store[key] = [trimmed copy];
        } else {
            [store removeObjectForKey:key];
        }
    }
}

+ (nullable NSString *)consumePendingRememberPasswordForHostID:(nullable NSString *)hostID {
    NSString *key = [self normalizedHostKey:hostID];
    if (!key.length) return nil;
    @synchronized (PLDeviceAccess.class) {
        NSMutableDictionary<NSString *, NSString *> *store = [self pendingRememberedPasswords];
        NSString *pwd = store[key];
        [store removeObjectForKey:key];
        return pwd.length ? pwd : nil;
    }
}

+ (void)saveRememberedPassword:(nullable NSString *)password forHostID:(nullable NSString *)hostID {
    NSString *key = [self normalizedHostKey:hostID];
    if (!key.length) return;
    NSString *trimmed = [password isKindOfClass:NSString.class]
        ? [password stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet]
        : nil;
    NSDictionary *query = @{
        (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService: PLRememberedPasswordService,
        (__bridge id)kSecAttrAccount: key,
    };
    if (!trimmed.length || trimmed.length > 128) {
        SecItemDelete((__bridge CFDictionaryRef)query);
        return;
    }
    NSData *data = [trimmed dataUsingEncoding:NSUTF8StringEncoding];
    if (!data.length) return;
    NSDictionary *update = @{ (__bridge id)kSecValueData: data };
    OSStatus status = SecItemUpdate((__bridge CFDictionaryRef)query, (__bridge CFDictionaryRef)update);
    if (status == errSecItemNotFound) {
        NSMutableDictionary *add = [query mutableCopy];
        add[(__bridge id)kSecValueData] = data;
        add[(__bridge id)kSecAttrAccessible] = (__bridge id)kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly;
        SecItemAdd((__bridge CFDictionaryRef)add, NULL);
    }
}

+ (nullable NSString *)rememberedPasswordForHostID:(nullable NSString *)hostID {
    NSString *key = [self normalizedHostKey:hostID];
    if (!key.length) return nil;
    NSDictionary *query = @{
        (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService: PLRememberedPasswordService,
        (__bridge id)kSecAttrAccount: key,
        (__bridge id)kSecReturnData: @YES,
        (__bridge id)kSecMatchLimit: (__bridge id)kSecMatchLimitOne,
    };
    CFTypeRef result = NULL;
    OSStatus status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &result);
    if (status != errSecSuccess || !result) return nil;
    NSData *data = (__bridge_transfer NSData *)result;
    NSString *pwd = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
    NSString *trimmed = [pwd stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    return (trimmed.length > 0 && trimmed.length <= 128) ? trimmed : nil;
}

+ (void)clearRememberedPasswordForHostID:(nullable NSString *)hostID {
    [self saveRememberedPassword:nil forHostID:hostID];
}

+ (NSMutableDictionary<NSString *, NSString *> *)sessionReconnectPasswords {
    static NSMutableDictionary<NSString *, NSString *> *store = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        store = [NSMutableDictionary dictionary];
    });
    return store;
}

+ (void)setSessionReconnectPassword:(nullable NSString *)password forHostID:(nullable NSString *)hostID {
    NSString *key = [self normalizedHostKey:hostID];
    if (!key.length) return;
    NSString *trimmed = [password isKindOfClass:NSString.class]
        ? [password stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet]
        : nil;
    @synchronized (PLDeviceAccess.class) {
        NSMutableDictionary<NSString *, NSString *> *store = [self sessionReconnectPasswords];
        if (trimmed.length > 0 && trimmed.length <= 256) {
            store[key] = [trimmed copy];
        } else {
            [store removeObjectForKey:key];
        }
    }
}

+ (BOOL)activateSessionReconnectForHostID:(nullable NSString *)hostID {
    NSString *key = [self normalizedHostKey:hostID];
    if (!key.length) return NO;
    NSString *cached = nil;
    @synchronized (PLDeviceAccess.class) {
        cached = [[self sessionReconnectPasswords][key] copy];
    }
    if (cached.length > 0) {
        [self setPendingPassword:cached forHostId:hostID];
        return YES;
    }
    return NO;
}

+ (void)clearSessionReconnectPasswordForHostID:(nullable NSString *)hostID {
    NSString *key = [self normalizedHostKey:hostID];
    @synchronized (PLDeviceAccess.class) {
        NSMutableDictionary<NSString *, NSString *> *store = [self sessionReconnectPasswords];
        if (key.length > 0) {
            [store removeObjectForKey:key];
        } else {
            [store removeAllObjects];
        }
    }
}

+ (NSString *)normalizedHostKey:(NSString *)hostID {
    return hostID.length ? [hostID.lowercaseString stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet] : @"";
}

+ (BOOL)isReauthRequiredStatus:(NSString *)status {
    if (!status.length) return NO;
    static NSSet<NSString *> *statuses = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        statuses = [NSSet setWithArray:@[
            @"PasswordRequired",
            @"PasswordRejected",
            @"ApprovalRequired",
            @"ApprovalTimedOut",
            @"ApprovalInterrupted",
            @"Declined",
            @"ApprovalDenied",
            @"InviteRequired",
            @"Revoked",
            @"Unauthorized",
            @"ProofRejected",
        ]];
    });
    return [statuses containsObject:status];
}

+ (void)clearPermitForHostID:(NSString *)hostID {
    NSString *key = [self normalizedHostKey:hostID];
    if (!key.length) return;
    @synchronized (PLDeviceAccess.class) {
        [[self warmedPermits] removeObjectForKey:key];
    }
}

+ (NSString *)clearWarmAuthRejectionForHostID:(NSString *)hostID {
    NSString *key = [self normalizedHostKey:hostID];
    if (!key.length) return nil;
    @synchronized (PLDeviceAccess.class) {
        NSMutableDictionary<NSString *, NSString *> *rejections = [self warmAuthRejections];
        NSString *existing = rejections[key];
        [rejections removeObjectForKey:key];
        return existing;
    }
}

+ (void)recordWarmAuthRejection:(NSString *)status forHostID:(NSString *)hostID {
    NSString *key = [self normalizedHostKey:hostID];
    if (!key.length || !status.length) return;
    @synchronized (PLDeviceAccess.class) {
        [[self warmedPermits] removeObjectForKey:key];
        [self warmAuthRejections][key] = [status copy];
    }
}

+ (void)cacheWarmedPermit:(MobileAccessGrant *)grant forHostID:(NSString *)hostID address:(NSString *)address {
    NSString *key = [self normalizedHostKey:hostID];
    if (!key.length || !address.length || !grant.permit.length) return;
    NSTimeInterval expires = NSProcessInfo.processInfo.systemUptime + kPLDeviceAccessPermitTTLSeconds;
    @synchronized (PLDeviceAccess.class) {
        [[self warmAuthRejections] removeObjectForKey:key];
        [self warmedPermits][key] = @{
            @"address": address,
            @"grant": grant,
            @"expires": @(expires),
        };
    }
}

+ (void)warmPermitForHost:(TemporaryHost *)host {
    if (!host || !host.uuid.length || !host.activeAddress.length || !host.serverCert.length) return;
    NSString *key = [self normalizedHostKey:host.uuid];
    NSString *route = [host.activeAddress copy];
    NSString *address = [Utils addressPortStringToAddress:route];
    if (!key.length || !address.length) return;

    NSTimeInterval now = NSProcessInfo.processInfo.systemUptime;
    dispatch_group_t group = nil;
    @synchronized (PLDeviceAccess.class) {
        NSDictionary *existing = [self warmedPermits][key];
        if (existing && [existing[@"address"] caseInsensitiveCompare:address] == NSOrderedSame &&
            now + 5.0 < [existing[@"expires"] doubleValue]) {
            return;
        }
        NSDictionary *pending = [self pendingWarmups][key];
        if (pending && [pending[@"address"] caseInsensitiveCompare:address] == NSOrderedSame) {
            return;
        }
        [[self warmAuthRejections] removeObjectForKey:key];
        group = dispatch_group_create();
        dispatch_group_enter(group);
        [self pendingWarmups][key] = @{
            @"address": address,
            @"group": group,
        };
    }

    NSString *hostID = [host.uuid copy];
    NSData *serverCert = [host.serverCert copy];
    uint16_t httpsPort = host.httpsPort;
    NSString *deviceName = UIDevice.currentDevice.name.length ? UIDevice.currentDevice.name : @"iOS";

    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
        @try {
            NSError *error = nil;
            NSString *pin = MobileCertificatePin(serverCert, &error);
            if (error || !pin.length) return;
            NSData *certificate = [CryptoManager readCertFromFile];
            NSData *privateKey = [CryptoManager readKeyFromFile];
            uint16_t companionPort = PLResolveEnrollmentCompanionPort(address, httpsPort, hostID, pin,
                certificate, privateKey, 0, &error);
            if (!companionPort) return;
            MobileAccessGrant *grant = MobileAuthorizeDevice(address, companionPort, pin,
                certificate, privateKey, [PLDeviceSigner new], deviceName, nil, nil, NO, &error);
            if (error || !grant) return;
            if ([grant.status isEqualToString:@"Authorized"] && grant.certificate.length && grant.permit.length) {
                grant.gameStreamRoute = route;
                grant.companionPort = companionPort;
                grant.gameStreamHTTPSPort = httpsPort;
                [self cacheWarmedPermit:grant forHostID:hostID address:address];
            } else if ([self isReauthRequiredStatus:grant.status]) {
                [self recordWarmAuthRejection:grant.status forHostID:hostID];
                Log(LOG_W, @"DeviceAccess warmup requires reauth (%@) for host %@", grant.status, hostID);
            }
        } @finally {
            @synchronized (PLDeviceAccess.class) {
                NSDictionary *current = [self pendingWarmups][key];
                if (current && current[@"group"] == group) {
                    [[self pendingWarmups] removeObjectForKey:key];
                }
            }
            dispatch_group_leave(group);
        }
    });
}

+ (MobileAccessGrant *)takeWarmedPermitForHostID:(NSString *)hostID address:(NSString *)address timeoutMs:(int64_t)timeoutMs {
    NSString *key = [self normalizedHostKey:hostID];
    if (!key.length || !address.length) return nil;
    int64_t boundedMs = timeoutMs > 0 ? MIN(timeoutMs, kPLDeviceAccessWarmupTimeoutMs) : kPLDeviceAccessWarmupTimeoutMs;

    dispatch_group_t pendingGroup = nil;
    @synchronized (PLDeviceAccess.class) {
        NSDictionary *cached = [self warmedPermits][key];
        if (cached) {
            NSTimeInterval now = NSProcessInfo.processInfo.systemUptime;
            if ([cached[@"address"] caseInsensitiveCompare:address] == NSOrderedSame &&
                now < [cached[@"expires"] doubleValue]) {
                [[self warmedPermits] removeObjectForKey:key];
                return cached[@"grant"];
            }
            [[self warmedPermits] removeObjectForKey:key];
        }
        NSDictionary *pending = [self pendingWarmups][key];
        if (pending && [pending[@"address"] caseInsensitiveCompare:address] == NSOrderedSame) {
            pendingGroup = pending[@"group"];
        }
    }

    if (pendingGroup) {
        long waited = dispatch_group_wait(pendingGroup, dispatch_time(DISPATCH_TIME_NOW, boundedMs * NSEC_PER_MSEC));
        if (waited != 0) {
            Log(LOG_W, @"DeviceAccess warmup timed out after %lld ms for host %@ (%@); falling back cleanly",
                boundedMs, hostID, address);
            return nil;
        }
        @synchronized (PLDeviceAccess.class) {
            NSDictionary *cached = [self warmedPermits][key];
            if (cached && [cached[@"address"] caseInsensitiveCompare:address] == NSOrderedSame &&
                NSProcessInfo.processInfo.systemUptime < [cached[@"expires"] doubleValue]) {
                [[self warmedPermits] removeObjectForKey:key];
                return cached[@"grant"];
            }
        }
    }
    return nil;
}

+ (NSString *)awaitWarmAuthRejectionForHostID:(NSString *)hostID address:(NSString *)address timeoutMs:(int64_t)timeoutMs {
    NSString *key = [self normalizedHostKey:hostID];
    if (!key.length || !address.length) return nil;
    int64_t boundedMs = MAX((int64_t)100, timeoutMs > 0 ? MIN(timeoutMs, kPLDeviceAccessWarmupTimeoutMs) : kPLDeviceAccessWarmupTimeoutMs);

    dispatch_group_t pendingGroup = nil;
    @synchronized (PLDeviceAccess.class) {
        NSString *already = [self warmAuthRejections][key];
        if (already.length) return already;
        NSDictionary *pending = [self pendingWarmups][key];
        if (pending && [pending[@"address"] caseInsensitiveCompare:address] == NSOrderedSame) {
            pendingGroup = pending[@"group"];
        }
    }
    if (pendingGroup) {
        dispatch_group_wait(pendingGroup, dispatch_time(DISPATCH_TIME_NOW, boundedMs * NSEC_PER_MSEC));
    }
    @synchronized (PLDeviceAccess.class) {
        return [self warmAuthRejections][key];
    }
}

+ (BOOL)isPresentationLink:(NSString *)text {
    if (!text.length || text.length > 2048) return NO;
    NSURLComponents *url = [NSURLComponents componentsWithString:text];
    NSString *path = url.percentEncodedPath ?: @"";
    while (path.length > 1 && [path hasSuffix:@"/"]) {
        path = [path substringToIndex:path.length - 1];
    }
    if (![url.scheme.lowercaseString isEqual:@"https"] || !url.host.length || url.user || url.password ||
        (![path isEqual:@"/piulink/web"] && ![path hasSuffix:@"/piulink/web"])) return NO;
    NSString *fragment = url.percentEncodedFragment;
    return fragment.length == 137 &&
        [fragment rangeOfString:@"^[0-9a-f]{64}\\.[0-9a-f]{64}\\.present$" options:NSRegularExpressionSearch].location != NSNotFound;
}
+ (NSString *)marker:(TemporaryHost *)host {
    return [@"PiuLink.DeviceAccess." stringByAppendingString:host.uuid.lowercaseString ?: @""];
}
+ (BOOL)requiredForHost:(TemporaryHost *)host {
    NSString *link = [PiuLinkInvite savedLink:host.uuid];
    return host.requiresDeviceAccess || [NSUserDefaults.standardUserDefaults boolForKey:[self marker:host]] ||
        (link.length && MobileParseAccessInvite(link, nil).hostKey.length > 0);
}
+ (BOOL)hasConfirmedProtectedIdentityForHost:(TemporaryHost *)host {
    // The marker is written after successful authorization with the pinned Host key.
    return host.uuid.length && host.serverCert.length &&
        [NSUserDefaults.standardUserDefaults boolForKey:[self marker:host]];
}
+ (void)authorizeHost:(TemporaryHost *)host from:(UIViewController *)presenter completion:(void (^)(MobileAccessGrant *))completion {
    [self authorizeHost:host from:presenter challenge:nil attempt:nil completion:completion];
}

+ (void)authorizeHost:(TemporaryHost *)host from:(UIViewController *)presenter
            challenge:(PLDeviceAccessChallenge)challenge attempt:(NSProgress *)attempt
           completion:(void (^)(MobileAccessGrant *))completion {
    PLDeviceAccess *request = [self new];
    request.challenge = challenge;
    request.attempt = attempt;
    request.host = host;
    request.presenter = presenter;
    request.done = completion;
    request.gameStreamRoute = host.activeAddress;
    request.address = [Utils addressPortStringToAddress:request.gameStreamRoute];
    request.deviceName = UIDevice.currentDevice.name;
    request.hostID = host.uuid;
    request.httpsPort = host.httpsPort;
    if (attempt) {
        void (^previousCancel)(void) = attempt.cancellationHandler;
        __weak typeof(request) weakRequest = request;
        attempt.cancellationHandler = ^{
            [weakRequest cancelInFlightSockets];
            if (previousCancel) previousCancel();
        };
    }
    NSData *pairedCertificate = host.serverCert;
    NSDictionary *discovered = host.companionPortDiscoveryHint;
    if (host.pairState != PairStatePaired && [request.gameStreamRoute isEqual:discovered[@"route"]]) {
        request.unpairedPortHint = [discovered[@"port"] unsignedShortValue];
    }
    NSString *link = [PiuLinkInvite savedLink:host.uuid];
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        if (attempt.cancelled) { [request finishWithGrant:nil]; return; }
        NSError *error = nil;
        MobileAccessInvite *invite = link.length ? MobileParseAccessInvite(link, &error) : nil;
        if (error || (invite && [invite.hostID caseInsensitiveCompare:request.hostID] != NSOrderedSame)) {
            PLConnectionFailureDetail(@"auth", @"invalid", @"InviteHostMismatch", 0, -1, (int)error.code);
            [request fail:@"邀请与目标电脑不匹配。"]; return;
        }
        NSString *saved = pairedCertificate.length ? MobileCertificatePin(pairedCertificate, &error) : nil;
        if (error || (invite.hostKey.length && saved.length && ![saved isEqual:invite.hostKey])) {
            PLConnectionFailureDetail(@"auth", @"cert_mismatch", @"HostKeyMismatch", 0, -1, (int)error.code);
            [request fail:@"主机身份证书与本机保存的配对记录不符（可能主机已重装或重置证书）。可清除旧配对记录后重新配对。" offerRepair:YES];
            return;
        }
        if (invite.lanOnly) {
            NSArray<NSString *> *routes = [PiuLinkInvite localAddresses:link];
            BOOL allowed = [routes containsObject:request.gameStreamRoute];
            if (!allowed && request.address.length) {
                uint16_t reqPort = [Utils addressPortStringToPort:request.gameStreamRoute];
                if (reqPort == 0) reqPort = PLGameStreamDedicatedHTTPPort;
                for (NSString *route in routes) {
                    NSString *invHost = [Utils addressPortStringToAddress:route];
                    uint16_t invPort = [Utils addressPortStringToPort:route];
                    if (invPort == 0) invPort = PLGameStreamDedicatedHTTPPort;
                    if (invHost.length && [request.address caseInsensitiveCompare:invHost] == NSOrderedSame &&
                        (reqPort == invPort ||
                         (reqPort == PLGameStreamDedicatedHTTPPort && invPort == PLGameStreamLegacyHTTPPort) ||
                         (reqPort == PLGameStreamLegacyHTTPPort && invPort == PLGameStreamDedicatedHTTPPort))) {
                        allowed = YES;
                        break;
                    }
                }
            }
            if (!allowed && saved.length && [saved isEqualToString:invite.hostKey] &&
                request.address.length && ![DiscoveryManager isProhibitedAddress:request.address]) {
                // A paired LAN-only host retains its pinned TLS certificate across DHCP LAN IP or port changes.
                allowed = YES;
            }
            if (!allowed) {
                PLConnectionFailureDetail(@"auth", @"lan_only_mismatch", @"LanOnlyRouteMismatch", 0, -1, 0);
                [request fail:@"这台主机的邀请仅用于指定的局域网地址和端口。"];
                return;
            }
        }
        BOOL isLoopback = PLTunnelLoopback(request.address);
        // Already-paired hosts on direct LAN routes must not present a stale 120s invitation secret.
        request.secret = (saved.length && !isLoopback) ? nil : invite.secret;
        request.pin = saved.length ? saved : invite.hostKey;
        if (request.pin.length) {
            [request showConnectingWithStatus:@"正在验证主机身份并请求授权…"];
            [request submit:nil once:NO];
            return;
        }
        uint16_t httpPort = [Utils addressPortStringToPort:request.gameStreamRoute];
        BOOL defaultRoute =
            (httpPort == PLGameStreamDedicatedHTTPPort && request.httpsPort == PLGameStreamDedicatedHTTPSPort) ||
            (httpPort == PLGameStreamLegacyHTTPPort && request.httpsPort == PLGameStreamLegacyHTTPSPort);
        if (!defaultRoute || (request.unpairedPortHint && request.unpairedPortHint != PLDefaultCompanionPort)) {
            [request promptForCustomPortPin];
            return;
        }
        request.pin = MobileReadAccessPin(request.address, &error);
        if (error || request.pin.length != 64) {
            PLConnectionFailureDetail(@"auth", @"unreachable", @"ReadAccessPinFailed", PLDefaultCompanionPort, -1, (int)error.code);
            [request fail:@"无法读取主机标识。"]; return;
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            if (attempt.cancelled) { [request finishWithGrant:nil]; return; }
            UIAlertController *dialog = [UIAlertController alertControllerWithTitle:@"首次通过 IP 连接"
                message:[NSString stringWithFormat:@"请与 %@ 的电脑首页核对主机标识 %@。", host.name, [request.pin substringToIndex:16]]
                preferredStyle:UIAlertControllerStyleAlert];
            [dialog addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:^(UIAlertAction *a){ [request finishWithGrant:nil]; }]];
            [dialog addAction:[UIAlertAction actionWithTitle:@"标识一致" style:UIAlertActionStyleDefault handler:^(UIAlertAction *a){ [request submit:nil once:NO]; }]];
            [request presentDialog:dialog];
        });
    });
}
static NSString *PLConfirmedHostPin(NSString *text) {
    NSString *value = [[text stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet] uppercaseString];
    if (value.length != 64 || [value rangeOfCharacterFromSet:
        [NSCharacterSet characterSetWithCharactersInString:@"0123456789ABCDEF"].invertedSet].location != NSNotFound) return nil;
    return value;
}

- (void)cancelInFlightSockets {
    [self.approvalCancelToken cancel];
    self.approvalCancelToken = nil;
    [self.passwordCancelToken cancel];
    self.passwordCancelToken = nil;
}

- (NSString *)shortFingerprint {
    return self.pin.length ? [self.pin substringToIndex:MIN((NSUInteger)16, self.pin.length)] : @"";
}

- (void)dismissChallengeIfNeeded {
    if (!NSThread.isMainThread) {
        dispatch_async(dispatch_get_main_queue(), ^{
            [self dismissChallengeIfNeeded];
        });
        return;
    }
    if (!self.challengeVisible || !self.challenge) return;
    self.challengeVisible = NO;
    self.challenge(@"{\"plMatte\":true,\"type\":\"dismiss\"}", nil);
}

- (void)showConnectingWithStatus:(NSString *)statusText {
    if (!self.challenge || self.completed || self.attempt.cancelled) return;
    if (!NSThread.isMainThread) {
        dispatch_async(dispatch_get_main_queue(), ^{
            [self showConnectingWithStatus:statusText];
        });
        return;
    }
    if (self.completed || self.attempt.cancelled || self.challengeVisible) return;
    self.challengeVisible = YES;
    NSDictionary *payload = @{
        @"plMatte": @YES,
        @"mode": @"connecting",
        @"fingerprint": [self shortFingerprint],
        @"statusText": statusText ?: @"正在连接主机…",
        @"waitingHost": @YES,
        @"busy": @NO,
        @"clearPassword": @NO,
    };
    NSData *jsonData = [NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
    NSString *json = jsonData ? [[NSString alloc] initWithData:jsonData encoding:NSUTF8StringEncoding] : @"";
    __weak typeof(self) weakSelf = self;
    self.challenge(json, ^(__unused NSString *password, __unused BOOL requestApproval, BOOL cancelled) {
        PLDeviceAccess *strongSelf = weakSelf;
        if (!strongSelf || strongSelf.completed) return;
        if (cancelled) {
            [strongSelf cancelInFlightSockets];
            [strongSelf dismissChallengeIfNeeded];
            [strongSelf finishWithGrant:nil];
        }
    });
}

- (void)showChallengeWithError:(NSString *)errorText waitingHost:(BOOL)waitingHost clearPassword:(BOOL)clearPassword {
    if (!self.challenge || self.completed || self.attempt.cancelled) return;
    [PLDeviceAccess consumePendingPasswordForHostId:self.hostID];
    self.challengeVisible = YES;
    NSDictionary *payload = @{
        @"plMatte": @YES,
        @"mode": @"access",
        @"fingerprint": [self shortFingerprint],
        @"error": errorText ?: @"",
        @"waitingHost": @(waitingHost),
        @"busy": @NO,
        @"clearPassword": @(clearPassword),
    };
    NSData *jsonData = [NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
    NSString *json = jsonData ? [[NSString alloc] initWithData:jsonData encoding:NSUTF8StringEncoding] : (errorText ?: @"");
    __weak typeof(self) weakSelf = self;
    self.challenge(json, ^(NSString *password, BOOL requestApproval, BOOL cancelled) {
        PLDeviceAccess *strongSelf = weakSelf;
        if (!strongSelf || strongSelf.completed) return;
        if (cancelled) {
            [strongSelf cancelInFlightSockets];
            [strongSelf dismissChallengeIfNeeded];
            [strongSelf finishWithGrant:nil];
            return;
        }
        if (requestApproval) {
            if (!strongSelf.approvalInFlight) {
                [strongSelf showChallengeWithError:@"" waitingHost:YES clearPassword:NO];
                [strongSelf startOwnerApprovalInBackground];
            }
            return;
        }
        if (password.length) {
            [strongSelf verifyPasswordConcurrently:password];
        }
    });
}

- (void)finishWithGrant:(MobileAccessGrant *)grant {
    if (!NSThread.isMainThread) {
        dispatch_async(dispatch_get_main_queue(), ^{
            [self finishWithGrant:grant];
        });
        return;
    }
    if (self.completed) return;
    self.completed = YES;
    [PLDeviceAccess consumePendingPasswordForHostId:self.hostID];
    [self cancelInFlightSockets];
    [self dismissChallengeIfNeeded];
    void (^callback)(MobileAccessGrant *) = self.done;
    self.done = nil;
    if (callback) callback(grant);
}

- (void)presentDialog:(UIAlertController *)dialog {
    UIViewController *presenter = self.presenter;
    if (!presenter) { [self finishWithGrant:nil]; return; }
    void (^show)(void) = ^{
        if (self.attempt.cancelled) { [self finishWithGrant:nil]; return; }
        if (!presenter.viewIfLoaded.window || presenter.presentedViewController) {
            [self finishWithGrant:nil];
            return;
        }
        [presenter presentViewController:dialog animated:YES completion:nil];
    };
    UIViewController *presented = presenter.presentedViewController;
    id<UIViewControllerTransitionCoordinator> transition = presented.transitionCoordinator ?: presenter.transitionCoordinator;
    if (presented && presented.isBeingDismissed && transition &&
        [transition animateAlongsideTransition:nil completion:^(__unused id<UIViewControllerTransitionCoordinatorContext> ctx) { show(); }]) {
        return;
    }
    show();
}

- (void)promptForCustomPortPin {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (self.attempt.cancelled) { [self finishWithGrant:nil]; return; }
        UIAlertController *dialog = [UIAlertController alertControllerWithTitle:@"核对主机标识"
            message:[NSString stringWithFormat:@"请从 %@ 的主机设置复制完整的 64 位主机标识。核对后才会连接自定义端口。",
                self.host.name ?: @"主机"]
            preferredStyle:UIAlertControllerStyleAlert];
        [dialog addTextFieldWithConfigurationHandler:^(UITextField *field) {
            field.placeholder = @"64 位主机标识";
            field.accessibilityIdentifier = @"piulink.hostFingerprint";
            field.autocorrectionType = UITextAutocorrectionTypeNo;
            field.autocapitalizationType = UITextAutocapitalizationTypeAllCharacters;
            field.spellCheckingType = UITextSpellCheckingTypeNo;
            field.keyboardType = UIKeyboardTypeASCIICapable;
        }];
        __weak UITextField *weakField = dialog.textFields.firstObject;
        [dialog addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel
            handler:^(UIAlertAction *action) { [self finishWithGrant:nil]; }]];
        UIAlertAction *verify = [UIAlertAction actionWithTitle:@"验证并连接" style:UIAlertActionStyleDefault
            handler:^(UIAlertAction *action) {
                self.pin = PLConfirmedHostPin(weakField.text);
                if (self.pin.length) [self submit:nil once:NO];
                else [self finishWithGrant:nil];
            }];
        verify.enabled = NO;
        __weak UIAlertAction *weakVerify = verify;
        [weakField addAction:[UIAction actionWithHandler:^(UIAction *action) {
            weakVerify.enabled = PLConfirmedHostPin(weakField.text) != nil;
        }] forControlEvents:UIControlEventEditingChanged];
        [dialog addAction:verify];
        [self presentDialog:dialog];
    });
}

- (void)clearLocalPairingForRepair {
    self.host.serverCert = nil;
    self.host.pairState = PairStateUnpaired;
    [PLDeviceAccess clearPermitForHostID:self.hostID];
    [PLDeviceAccess clearRememberedPasswordForHostID:self.hostID];
    [PLDeviceAccess clearSessionReconnectPasswordForHostID:self.hostID];
    [PLDeviceAccess clearWarmAuthRejectionForHostID:self.hostID];
    if (self.host) {
        [NSUserDefaults.standardUserDefaults removeObjectForKey:[PLDeviceAccess marker:self.host]];
    }
    Log(LOG_I, @"Cleared stale local pairing state for host %@ after cert_mismatch", self.hostID ?: @"unknown");
}

- (void)fail:(NSString *)message {
    [self fail:message offerRepair:NO];
}

- (void)fail:(NSString *)message offerRepair:(BOOL)offerRepair {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (self.completed || self.attempt.cancelled) { [self finishWithGrant:nil]; return; }
        [self cancelInFlightSockets];
        [self dismissChallengeIfNeeded];
        UIAlertController *alert = [UIAlertController alertControllerWithTitle:offerRepair ? @"配对证书已失效" : @"连接未完成"
                                                                       message:message
                                                                preferredStyle:UIAlertControllerStyleAlert];
        if (offerRepair && self.host.serverCert.length) {
            [alert addAction:[UIAlertAction actionWithTitle:@"清除旧配对并重配" style:UIAlertActionStyleDestructive handler:^(UIAlertAction *action){
                [self clearLocalPairingForRepair];
                [self finishWithGrant:nil];
            }]];
            [alert addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:^(UIAlertAction *action){
                [self finishWithGrant:nil];
            }]];
        } else {
            [alert addAction:[UIAlertAction actionWithTitle:@"好" style:UIAlertActionStyleCancel handler:^(UIAlertAction *action){
                [self finishWithGrant:nil];
            }]];
        }
        [self presentDialog:alert];
    });
}

- (BOOL)completeAuthorizedGrant:(MobileAccessGrant *)grant elapsedMs:(int)elapsedMs {
    if (![grant.status isEqualToString:@"Authorized"] || !grant.certificate.length || !grant.permit.length) {
        return NO;
    }
    if (self.host.serverCert.length && ![self.host.serverCert isEqual:grant.certificate]) {
        PLConnectionFailureDetail(@"auth", @"cert_mismatch", @"PeerCertChanged", self.companionPort, elapsedMs, 0);
        [self fail:@"配对期间主机证书已变更（主机可能已重装或重置）。请清除旧配对记录后重新连接配对。" offerRepair:YES];
        return YES;
    }
    if (![self.gameStreamRoute isEqualToString:self.host.activeAddress] ||
        [self.hostID caseInsensitiveCompare:self.host.uuid] != NSOrderedSame || self.httpsPort != self.host.httpsPort) {
        PLConnectionFailureDetail(@"auth", @"invalid", @"HostRouteChanged", self.companionPort, elapsedMs, 0);
        [self fail:@"主机地址已变更。请重新连接。"];
        return YES;
    }
    grant.gameStreamRoute = self.gameStreamRoute;
    grant.companionPort = self.companionPort;
    grant.gameStreamHTTPSPort = self.httpsPort;
    if (self.lastSubmittedPassword.length) {
        [PLDeviceAccess setSessionReconnectPassword:self.lastSubmittedPassword forHostID:self.hostID];
    }
    [PLDeviceAccess consumePendingPasswordForHostId:self.hostID];
    NSString *toRemember = [PLDeviceAccess consumePendingRememberPasswordForHostID:self.hostID];
    if (toRemember.length) {
        [PLDeviceAccess saveRememberedPassword:toRemember forHostID:self.hostID];
    }
    [PLDeviceAccess clearWarmAuthRejectionForHostID:self.hostID];
    Log(LOG_I, @"Protected device authorization accepted on companion port %u", (unsigned)self.companionPort);
    [NSUserDefaults.standardUserDefaults setBool:YES forKey:[PLDeviceAccess marker:self.host]];
    [self finishWithGrant:grant];
    return YES;
}

- (void)startOwnerApprovalInBackground {
    if (self.completed || self.attempt.cancelled || self.approvalInFlight) return;
    NSString *deviceName = self.deviceName.length ? self.deviceName : @"iOS";
    PLAuthorizeCancelToken *token = [PLAuthorizeCancelToken new];
    self.approvalCancelToken = token;
    self.approvalInFlight = YES;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        if (self.attempt.cancelled || token.isCancelled) {
            dispatch_async(dispatch_get_main_queue(), ^{
                if (self.approvalCancelToken == token) {
                    self.approvalInFlight = NO;
                    self.approvalCancelToken = nil;
                }
            });
            return;
        }
        NSError *error = nil;
        NSData *certificate = [CryptoManager readCertFromFile];
        NSData *key = [CryptoManager readKeyFromFile];
        NSTimeInterval authStarted = NSDate.date.timeIntervalSinceReferenceDate;
        MobileAccessGrant *grant = MobileAuthorizeDeviceCancellable(self.address, self.companionPort, self.pin,
            certificate, key, [PLDeviceSigner new], deviceName, nil, self.secret, YES, token, &error);
        int elapsedMs = (int)MAX(0, (NSDate.date.timeIntervalSinceReferenceDate - authStarted) * 1000.0);
        dispatch_async(dispatch_get_main_queue(), ^{
            if (self.approvalCancelToken == token) {
                self.approvalInFlight = NO;
                self.approvalCancelToken = nil;
            }
            if (self.completed || self.attempt.cancelled || token.isCancelled ||
                [grant.status isEqualToString:@"ApprovalCancelled"]) {
                return;
            }
            if (error) {
                if ([error.domain isEqualToString:NSCocoaErrorDomain] && error.code == NSUserCancelledError) {
                    return;
                }
                if ([error.domain isEqualToString:NSURLErrorDomain] && error.code == NSURLErrorCancelled) {
                    return;
                }
                if ([error.domain isEqualToString:PLMobileBridgeErrorDomain] &&
                    error.code == PLMobileBridgeErrorDeviceAccessUnreachable) {
                    PLConnectionFailureDetail(@"auth", @"unreachable", @"CompanionUnreachable", self.companionPort, elapsedMs, (int)error.code);
                    [self fail:[NSString stringWithFormat:@"无法连接主机的设备授权服务（TCP %u）。请检查电脑上的 PiuLink 主机是否正在运行。",
                        (unsigned)self.companionPort]];
                } else {
                    BOOL certMismatch = self.host.serverCert.length > 0 && PLIsCertMismatchError(error);
                    PLConnectionFailureDetail(@"auth", certMismatch ? @"cert_mismatch" : @"tls", PLAuthorizeExchangeSymbol(error), self.companionPort, elapsedMs, (int)error.code);
                    [self fail:certMismatch
                        ? @"设备证书校验未通过（主机可能已重装或重置配对）。可清除旧配对记录后重新配对。"
                        : @"设备授权未完成。请检查主机上的授权状态后重试。"
                   offerRepair:certMismatch];
                }
                return;
            }
            if ([self completeAuthorizedGrant:grant elapsedMs:elapsedMs]) return;
            if ([PLDeviceAccess isReauthRequiredStatus:grant.status]) {
                [PLDeviceAccess recordWarmAuthRejection:grant.status forHostID:self.hostID];
            }
            if ([grant.status isEqualToString:@"ApprovalDenied"]) {
                PLConnectionFailureDetail(@"auth", @"host_declined", grant.status, self.companionPort, elapsedMs, 0);
                [self fail:@"主机已拒绝本次连接"];
                return;
            }
            if ([grant.status isEqualToString:@"Declined"]) {
                PLConnectionFailureDetail(@"auth", @"host_declined", grant.status, self.companionPort, elapsedMs, 0);
                if (self.challenge) {
                    [self showChallengeWithError:@"主机已拒绝本次授权请求，请输入连接密码或重试。"
                                     waitingHost:NO
                                   clearPassword:NO];
                } else {
                    [self fail:@"主机已拒绝本次连接"];
                }
                return;
            }
            if ([grant.status isEqualToString:@"ApprovalTimedOut"] || [grant.status isEqualToString:@"ApprovalInterrupted"]) {
                PLConnectionFailureDetail(@"auth",
                    PLAuthFailureReasonForStatus(grant.status),
                    grant.status, self.companionPort, elapsedMs, 0);
                if (self.challenge) {
                    [self showChallengeWithError:@"主机未响应授权请求，请输入连接密码或重试。" waitingHost:NO clearPassword:NO];
                } else {
                    [self fail:@"未收到主机授权。请重试或使用连接密码。"];
                }
                return;
            }
            BOOL certMismatch = PLIsCertMismatchFailureStatus(grant.status);
            PLConnectionFailureDetail(@"auth",
                PLAuthFailureReasonForStatus(grant.status),
                grant.status.length ? grant.status : @"AuthRejected", self.companionPort, elapsedMs, 0);
            NSString *failureMessage = [grant.status isEqualToString:@"InviteRequired"]
                ? PLInviteRequiredMessage(self.host)
                : certMismatch
                    ? @"设备配对凭据已失效或主机已撤销授权。可清除旧配对记录后重新配对。"
                    : @"主机未授权此设备。";
            [self fail:failureMessage offerRepair:certMismatch];
        });
    });
}

- (void)verifyPasswordConcurrently:(NSString *)password {
    if (self.completed || self.attempt.cancelled || self.passwordInFlight || !password.length) return;
    self.lastSubmittedPassword = password;
    NSString *deviceName = self.deviceName.length ? self.deviceName : @"iOS";
    PLAuthorizeCancelToken *token = [PLAuthorizeCancelToken new];
    self.passwordCancelToken = token;
    self.passwordInFlight = YES;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        if (self.attempt.cancelled || token.isCancelled) {
            dispatch_async(dispatch_get_main_queue(), ^{
                if (self.passwordCancelToken == token) {
                    self.passwordInFlight = NO;
                    self.passwordCancelToken = nil;
                }
            });
            return;
        }
        NSError *error = nil;
        NSData *certificate = [CryptoManager readCertFromFile];
        NSData *key = [CryptoManager readKeyFromFile];
        NSTimeInterval authStarted = NSDate.date.timeIntervalSinceReferenceDate;
        MobileAccessGrant *grant = MobileAuthorizeDeviceCancellable(self.address, self.companionPort, self.pin,
            certificate, key, [PLDeviceSigner new], deviceName, password, self.secret, NO, token, &error);
        int elapsedMs = (int)MAX(0, (NSDate.date.timeIntervalSinceReferenceDate - authStarted) * 1000.0);
        dispatch_async(dispatch_get_main_queue(), ^{
            if (self.passwordCancelToken == token) {
                self.passwordInFlight = NO;
                self.passwordCancelToken = nil;
            }
            if (self.completed || self.attempt.cancelled || token.isCancelled ||
                [grant.status isEqualToString:@"ApprovalCancelled"]) {
                return;
            }
            if (error) {
                if (([error.domain isEqualToString:NSCocoaErrorDomain] && error.code == NSUserCancelledError) ||
                    ([error.domain isEqualToString:NSURLErrorDomain] && error.code == NSURLErrorCancelled)) {
                    return;
                }
                BOOL unreachable = [error.domain isEqualToString:PLMobileBridgeErrorDomain] &&
                    error.code == PLMobileBridgeErrorDeviceAccessUnreachable;
                PLConnectionFailureDetail(@"auth", unreachable ? @"unreachable" : @"tls",
                    unreachable ? @"CompanionUnreachable" : PLAuthorizeExchangeSymbol(error),
                    self.companionPort, elapsedMs, (int)error.code);
                NSString *msg = unreachable
                    ? [NSString stringWithFormat:@"无法连接主机的设备授权服务（TCP %u），请检查主机状态后重试。", (unsigned)self.companionPort]
                    : @"密码校验未完成（网络或握手异常），请重试或等待主机确认。";
                if (self.challenge) {
                    [self showChallengeWithError:msg
                                     waitingHost:self.approvalInFlight
                                   clearPassword:NO];
                } else {
                    [self fail:msg];
                }
                return;
            }
            if ([self completeAuthorizedGrant:grant elapsedMs:elapsedMs]) return;
            if ([PLDeviceAccess isReauthRequiredStatus:grant.status]) {
                [PLDeviceAccess recordWarmAuthRejection:grant.status forHostID:self.hostID];
            }
            if ([grant.status isEqualToString:@"PasswordRejected"]) {
                PLConnectionFailureDetail(@"auth", @"password_rejected", @"PasswordRejected", self.companionPort, elapsedMs, 0);
                self.wrongPasswordAttempts += 1;
                if (self.wrongPasswordAttempts >= 3) {
                    [self fail:@"密码连续错误 3 次，已退出本次连接"];
                    return;
                }
                NSInteger remaining = 3 - self.wrongPasswordAttempts;
                NSString *msg = [NSString stringWithFormat:@"密码错误（还可重试 %ld 次）", (long)remaining];
                if (self.challenge) {
                    [self showChallengeWithError:msg waitingHost:self.approvalInFlight clearPassword:YES];
                } else {
                    [self fail:msg];
                }
                return;
            }
            if ([grant.status isEqualToString:@"ApprovalDenied"]) {
                PLConnectionFailureDetail(@"auth", @"host_declined", grant.status, self.companionPort, elapsedMs, 0);
                [self fail:@"主机已拒绝本次连接"];
                return;
            }
            if ([grant.status isEqualToString:@"Declined"]) {
                PLConnectionFailureDetail(@"auth", @"host_declined", grant.status, self.companionPort, elapsedMs, 0);
                if (self.challenge) {
                    [self showChallengeWithError:@"主机已拒绝本次授权请求，请输入连接密码或重试。"
                                     waitingHost:self.approvalInFlight
                                   clearPassword:NO];
                } else {
                    [self fail:@"主机已拒绝本次连接"];
                }
                return;
            }
            BOOL certMismatch = PLIsCertMismatchFailureStatus(grant.status);
            PLConnectionFailureDetail(@"auth",
                PLAuthFailureReasonForStatus(grant.status),
                grant.status.length ? grant.status : @"AuthRejected", self.companionPort, elapsedMs, 0);
            NSString *failureMessage = [grant.status isEqualToString:@"InviteRequired"]
                ? PLInviteRequiredMessage(self.host)
                : certMismatch
                    ? @"设备配对凭据已失效或主机已撤销授权。可清除旧配对记录后重新配对。"
                    : @"主机未授权此设备。";
            [self fail:failureMessage offerRepair:certMismatch];
        });
    });
}

- (void)submit:(NSString *)password once:(BOOL)once {
    NSString *deviceName = self.deviceName.length ? self.deviceName : @"iOS";
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        if (self.attempt.cancelled) { [self finishWithGrant:nil]; return; }
        if (!password.length && !once) {
            MobileAccessGrant *warmed = [PLDeviceAccess takeWarmedPermitForHostID:self.hostID
                                                                          address:self.address
                                                                        timeoutMs:kPLDeviceAccessWarmupTimeoutMs];
            if (warmed && [warmed.status isEqualToString:@"Authorized"] && warmed.permit.length) {
                dispatch_async(dispatch_get_main_queue(), ^{
                    if (self.completed || self.attempt.cancelled) { [self finishWithGrant:nil]; return; }
                    if (warmed.companionPort) self.companionPort = warmed.companionPort;
                    [self completeAuthorizedGrant:warmed elapsedMs:0];
                });
                return;
            }
        }
        NSError *error = nil;
        NSData *certificate = [CryptoManager readCertFromFile];
        NSData *key = [CryptoManager readKeyFromFile];
        if (!self.companionPort) {
            // A paired host always uses the authenticated GameStream route; unpaired or revoked hosts may use the discovered companion port hint.
            uint16_t hint = self.host.pairState == PairStatePaired ? 0 : self.unpairedPortHint;
            self.companionPort = PLResolveEnrollmentCompanionPort(self.address, self.httpsPort, self.hostID, self.pin,
                certificate, key, hint, &error);
            if (!self.companionPort) {
                PLConnectionFailureDetail(@"auth", @"unreachable", @"ResolveCompanionPortFailed", self.httpsPort, -1, (int)error.code);
                [self fail:@"无法验证主机的服务端口。请核对主机标识和连接地址。"];
                return;
            }

            Log(LOG_I, @"Protected Host route resolved (HTTPS %u, companion %u)",
                (unsigned)(self.httpsPort ?: PLDefaultGameStreamHTTPSPort), (unsigned)self.companionPort);
        }
        if (self.attempt.cancelled) { [self finishWithGrant:nil]; return; }
        NSString *effectivePassword = password;
        BOOL usedRememberedPassword = NO;
        if (!effectivePassword.length && !once) {
            NSString *prefilled = [PLDeviceAccess consumePendingPasswordForHostId:self.hostID];
            if (prefilled.length) {
                effectivePassword = prefilled;
            } else {
                NSString *remembered = [PLDeviceAccess rememberedPasswordForHostID:self.hostID];
                if (remembered.length) {
                    effectivePassword = remembered;
                    usedRememberedPassword = YES;
                }
            }
        }
        self.lastSubmittedPassword = effectivePassword;
        NSTimeInterval authStarted = NSDate.date.timeIntervalSinceReferenceDate;
        MobileAccessGrant *grant = MobileAuthorizeDevice(self.address, self.companionPort, self.pin,
            certificate, key, [PLDeviceSigner new], deviceName, effectivePassword, self.secret, once, &error);
        int elapsedMs = (int)MAX(0, (NSDate.date.timeIntervalSinceReferenceDate - authStarted) * 1000.0);
        dispatch_async(dispatch_get_main_queue(), ^{
            if (self.completed || self.attempt.cancelled) { [self finishWithGrant:nil]; return; }
            if (error) {
                if ([error.domain isEqualToString:PLMobileBridgeErrorDomain] &&
                    error.code == PLMobileBridgeErrorDeviceAccessUnreachable) {
                    PLConnectionFailureDetail(@"auth", @"unreachable", @"CompanionUnreachable", self.companionPort, elapsedMs, (int)error.code);
                    [self fail:[NSString stringWithFormat:@"无法连接主机的设备授权服务（TCP %u）。请检查电脑上的 PiuLink 主机是否正在运行。",
                        (unsigned)self.companionPort]];
                    Log(LOG_W, @"Protected device access service not reachable on TCP %u", (unsigned)self.companionPort);
                } else {
                    BOOL certMismatch = self.host.serverCert.length > 0 && PLIsCertMismatchError(error);
                    PLConnectionFailureDetail(@"auth", certMismatch ? @"cert_mismatch" : @"tls", PLAuthorizeExchangeSymbol(error), self.companionPort, elapsedMs, (int)error.code);
                    [self fail:certMismatch
                        ? @"设备证书校验未通过（主机可能已重装或重置配对）。可清除旧配对记录后重新配对。"
                        : @"设备授权未完成。请检查主机上的授权状态后重试。"
                   offerRepair:certMismatch];
                    Log(LOG_W, @"Protected device authorization exchange failed on TCP %u (domain=%@, code=%ld)",
                        (unsigned)self.companionPort, error.domain ?: @"unknown", (long)error.code);
                }
                return;
            }
            if ([self completeAuthorizedGrant:grant elapsedMs:elapsedMs]) return;
            if ([PLDeviceAccess isReauthRequiredStatus:grant.status]) {
                [PLDeviceAccess recordWarmAuthRejection:grant.status forHostID:self.hostID];
            }
            if ([grant.status isEqualToString:@"InviteRequired"] && self.host.serverCert.length &&
                self.secret.length && !self.retriedWithoutSecret) {
                // Retry once without a stale saved invitation secret so paired devices can use password or owner approval.
                self.retriedWithoutSecret = YES;
                self.secret = nil;
                [self submit:password once:once];
                return;
            }
            BOOL initialProofRecovery = !effectivePassword.length && !once && [grant.status isEqualToString:@"ProofRejected"];
            BOOL unanswered = [grant.status isEqualToString:@"ApprovalTimedOut"] || [grant.status isEqualToString:@"ApprovalInterrupted"];
            BOOL declinedSoft = [grant.status isEqualToString:@"Declined"] && self.challenge != nil;
            if (unanswered) {
                PLConnectionFailureDetail(@"auth",
                    PLAuthFailureReasonForStatus(grant.status),
                    grant.status, self.companionPort, elapsedMs, 0);
            } else if (declinedSoft) {
                PLConnectionFailureDetail(@"auth", @"host_declined", grant.status, self.companionPort, elapsedMs, 0);
                [self showChallengeWithError:@"主机已拒绝本次授权请求，请输入连接密码或重试。"
                                 waitingHost:NO
                               clearPassword:NO];
                return;
            } else if ([grant.status isEqualToString:@"PasswordRejected"]) {
                PLConnectionFailureDetail(@"auth", @"password_rejected", @"PasswordRejected", self.companionPort, elapsedMs, 0);
                self.lastSubmittedPassword = nil;
                [PLDeviceAccess clearSessionReconnectPasswordForHostID:self.hostID];
                [PLDeviceAccess clearRememberedPasswordForHostID:self.hostID];
                [PLDeviceAccess consumePendingRememberPasswordForHostID:self.hostID];
                if (!usedRememberedPassword) {
                    self.wrongPasswordAttempts += 1;
                    if (self.wrongPasswordAttempts >= 3) {
                        [self fail:@"密码连续错误 3 次，已退出本次连接"];
                        return;
                    }
                }
            } else if (![grant.status isEqualToString:@"PasswordRequired"] && !initialProofRecovery) {
                BOOL certMismatch = PLIsCertMismatchFailureStatus(grant.status);
                PLConnectionFailureDetail(@"auth",
                    PLAuthFailureReasonForStatus(grant.status),
                    grant.status.length ? grant.status : @"AuthRejected", self.companionPort, elapsedMs, 0);
                NSString *failureMessage = ([grant.status isEqualToString:@"Declined"] || [grant.status isEqualToString:@"ApprovalDenied"])
                    ? @"主机已拒绝本次连接"
                    : [grant.status isEqualToString:@"InviteRequired"]
                        ? PLInviteRequiredMessage(self.host)
                        : certMismatch
                            ? @"设备配对凭据已失效或主机已撤销授权。可清除旧配对记录后重新配对。"
                            : @"主机未授权此设备。";
                [self fail:failureMessage offerRepair:certMismatch]; return;
            }
            if (self.challenge) {
                // Unified waiting + concurrent password flow: immediately trigger Host approval in
                // background AND open the Matte Web modal so user can wait or enter password concurrently.
                NSString *errorText = [grant.status isEqualToString:@"PasswordRejected"]
                    ? [NSString stringWithFormat:@"密码错误（还可重试 %ld 次）", (long)(3 - self.wrongPasswordAttempts)]
                    : @"";
                [self showChallengeWithError:errorText waitingHost:YES clearPassword:[grant.status isEqualToString:@"PasswordRejected"]];
                [self startOwnerApprovalInBackground];
                return;
            }
            NSString *detail = unanswered ? @"未收到主机授权。可输入密码继续，或再次请求主机授权。" :
                initialProofRecovery ? @"设备身份需要重新验证。请输入连接密码，或请电脑主人授权。" :
                [grant.status isEqualToString:@"PasswordRejected"]
                    ? [NSString stringWithFormat:@"密码错误（还可重试 %ld 次）", (long)(3 - self.wrongPasswordAttempts)]
                    : @"输入连接密码，或请电脑主人授权。";
            UIAlertController *alert = [UIAlertController alertControllerWithTitle:self.host.name
                message:[NSString stringWithFormat:@"%@ · %@\n%@\n反诈骗提醒：请勿按陌生客服要求远程操作。", self.address, [self shortFingerprint], detail]
                preferredStyle:UIAlertControllerStyleAlert];
            [alert addTextFieldWithConfigurationHandler:^(UITextField *field){
                field.secureTextEntry = YES;
                field.placeholder = @"连接密码";
                field.accessibilityIdentifier = @"piulink.connectionPassword";
            }];
            __weak UIAlertController *weakAlert = alert;
            [alert addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:^(UIAlertAction *a){ [self finishWithGrant:nil]; }]];
            [alert addAction:[UIAlertAction actionWithTitle:@"请求主机授权" style:UIAlertActionStyleDefault handler:^(UIAlertAction *a){ [self submit:nil once:YES]; }]];
            UIAlertAction *usePassword = [UIAlertAction actionWithTitle:@"使用密码" style:UIAlertActionStyleDefault handler:^(UIAlertAction *a){
                NSString *pwd = weakAlert.textFields.firstObject.text;
                if (pwd.length) [self submit:pwd once:NO];
                else [self finishWithGrant:nil];
            }];
            UITextField *passwordField = alert.textFields.firstObject;
            usePassword.enabled = NO;
            __weak UIAlertAction *weakUsePassword = usePassword;
            __weak UITextField *weakPasswordField = passwordField;
            [passwordField addAction:[UIAction actionWithHandler:^(__kindof UIAction *action){
                weakUsePassword.enabled = weakPasswordField.text.length > 0;
            }] forControlEvents:UIControlEventEditingChanged];
            [alert addAction:usePassword];
            [self presentDialog:alert];
        });
    });
}
@end
