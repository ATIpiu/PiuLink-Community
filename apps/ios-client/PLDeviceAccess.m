#import "PLDeviceAccess.h"
#import "PLDiagnostics.h"
#import "Database/TemporaryHost.h"
#import "Crypto/CryptoManager.h"
#import "Network/PiuLinkInvite.h"
#import "Utility/Utils.h"
#import <Security/Security.h>

#import "PLAppleDeviceKey.h"

@interface PLDeviceSigner : PLAppleDeviceKey <MobileDeviceSigner>
@end
@implementation PLDeviceSigner
@end

@interface PLDeviceAccess ()
@property (strong) UIViewController *presenter;
@property (strong) TemporaryHost *host;
@property (copy) NSString *address, *gameStreamRoute, *hostID, *pin, *secret, *deviceName;
@property (nonatomic) uint16_t httpsPort, companionPort, unpairedPortHint;
@property (nonatomic) BOOL retriedWithoutSecret, completed;
@property (copy) void (^done)(MobileAccessGrant *);
@property (copy) PLDeviceAccessChallenge challenge;
@property (strong) NSProgress *attempt;
@end

@implementation PLDeviceAccess
+ (BOOL)isPresentationLink:(NSString *)text {
    if (!text.length || text.length > 2048) return NO;
    NSURLComponents *url = [NSURLComponents componentsWithString:text];
    if (![url.scheme.lowercaseString isEqual:@"https"] || !url.host.length || url.user || url.password ||
        ![url.percentEncodedPath isEqual:@"/piulink/web"] || url.query) return NO;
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
    request.deviceName = UIDevice.currentDevice.name;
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
            PLConnectionFailureDetail(@"auth", @"tls", @"HostKeyMismatch", 0, -1, (int)error.code);
            [request fail:@"主机身份与保存的配对记录不符。"]; return;
        }
        if (invite.lanOnly) {
            NSArray<NSString *> *routes = [PiuLinkInvite localAddresses:link];
            BOOL allowed = [routes containsObject:request.gameStreamRoute];
            if (!allowed && saved.length && [saved isEqualToString:invite.hostKey]) {
                // A paired host may publish a new port on the same invited LAN address.
                // The subsequent connection still verifies the paired certificate and Host ID.
                for (NSString *route in routes) {
                    if ([request.address isEqualToString:[Utils addressPortStringToAddress:route]]) {
                        allowed = YES;
                        break;
                    }
                }
            }
            if (!allowed) {
                PLConnectionFailureDetail(@"auth", @"rejected", @"LanOnlyRouteMismatch", 0, -1, 0);
                [request fail:@"这台主机的邀请仅用于指定的局域网地址和端口。"];
                return;
            }
        }
        BOOL isLoopback = [request.address isEqualToString:@"127.0.0.1"] ||
            [request.address isEqualToString:@"::1"] ||
            [request.address caseInsensitiveCompare:@"localhost"] == NSOrderedSame;
        // Already-paired hosts on direct LAN routes must not present a stale 120s invitation secret.
        request.secret = (saved.length && !isLoopback) ? nil : invite.secret;
        request.pin = saved.length ? saved : invite.hostKey;
        if (request.pin.length) { [request submit:nil once:NO]; return; }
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

- (void)finishWithGrant:(MobileAccessGrant *)grant {
    if (!NSThread.isMainThread) {
        dispatch_async(dispatch_get_main_queue(), ^{
            [self finishWithGrant:grant];
        });
        return;
    }
    if (self.completed) return;
    self.completed = YES;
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

- (void)fail:(NSString *)message {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (self.attempt.cancelled) { [self finishWithGrant:nil]; return; }
        UIAlertController *alert = [UIAlertController alertControllerWithTitle:@"连接未完成" message:message preferredStyle:UIAlertControllerStyleAlert];
        [alert addAction:[UIAlertAction actionWithTitle:@"好" style:UIAlertActionStyleCancel handler:^(UIAlertAction *action){ [self finishWithGrant:nil]; }]];
        [self presentDialog:alert];
    });
}
- (void)submit:(NSString *)password once:(BOOL)once {
    NSString *deviceName = self.deviceName.length ? self.deviceName : @"iOS";
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        if (self.attempt.cancelled) { [self finishWithGrant:nil]; return; }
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
        NSTimeInterval authStarted = NSDate.date.timeIntervalSinceReferenceDate;
        MobileAccessGrant *grant = MobileAuthorizeDevice(self.address, self.companionPort, self.pin,
            certificate, key, [PLDeviceSigner new], self.deviceName, password, self.secret, once, &error);
        int elapsedMs = (int)MAX(0, (NSDate.date.timeIntervalSinceReferenceDate - authStarted) * 1000.0);
        dispatch_async(dispatch_get_main_queue(), ^{
            if (self.attempt.cancelled) { [self finishWithGrant:nil]; return; }
            if (error) {
                if ([error.domain isEqualToString:PLMobileBridgeErrorDomain] &&
                    error.code == PLMobileBridgeErrorDeviceAccessUnreachable) {
                    PLConnectionFailureDetail(@"auth", @"unreachable", @"CompanionUnreachable", self.companionPort, elapsedMs, (int)error.code);
                    [self fail:[NSString stringWithFormat:@"无法连接主机的设备授权服务（TCP %u）。请检查电脑上的 PiuLink 主机是否正在运行。",
                        (unsigned)self.companionPort]];
                    Log(LOG_W, @"Protected device access service not reachable on TCP %u", (unsigned)self.companionPort);
                } else {
                    PLConnectionFailureDetail(@"auth", @"tls", @"AuthorizeExchangeFailed", self.companionPort, elapsedMs, (int)error.code);
                    [self fail:@"设备授权未完成。请检查主机上的授权状态后重试。"];
                    Log(LOG_W, @"Protected device authorization exchange failed on TCP %u", (unsigned)self.companionPort);
                }
                return;
            }
            if ([grant.status isEqual:@"Authorized"] && grant.certificate.length && grant.permit.length) {
                if (self.host.serverCert.length && ![self.host.serverCert isEqual:grant.certificate]) {
                    PLConnectionFailureDetail(@"auth", @"tls", @"PeerCertChanged", self.companionPort, elapsedMs, 0);
                    [self fail:@"配对期间主机证书已改变。"]; return;
                }
                if (![self.gameStreamRoute isEqualToString:self.host.activeAddress] ||
                    [self.hostID caseInsensitiveCompare:self.host.uuid] != NSOrderedSame || self.httpsPort != self.host.httpsPort) {
                    PLConnectionFailureDetail(@"auth", @"invalid", @"HostRouteChanged", self.companionPort, elapsedMs, 0);
                    [self fail:@"主机地址已变更。请重新连接。"];
                    return;
                }
                grant.gameStreamRoute = self.gameStreamRoute;
                grant.companionPort = self.companionPort;
                grant.gameStreamHTTPSPort = self.httpsPort;
                Log(LOG_I, @"Protected device authorization accepted on companion port %u", (unsigned)self.companionPort);
                [NSUserDefaults.standardUserDefaults setBool:YES forKey:[PLDeviceAccess marker:self.host]];
                [self finishWithGrant:grant]; return;
            }
            if ([grant.status isEqual:@"InviteRequired"] && self.host.serverCert.length &&
                self.secret.length && !self.retriedWithoutSecret) {
                // Retry once without a stale saved invitation secret so paired devices can use password or owner approval.
                self.retriedWithoutSecret = YES;
                self.secret = nil;
                [self submit:password once:once];
                return;
            }
            BOOL initialProofRecovery = !password.length && !once && [grant.status isEqual:@"ProofRejected"];
            BOOL unanswered = [grant.status isEqual:@"ApprovalTimedOut"] || [grant.status isEqual:@"ApprovalInterrupted"];
            if (unanswered) {
                PLConnectionFailureDetail(@"auth",
                    [grant.status isEqual:@"ApprovalTimedOut"] ? @"timeout" : @"protocol",
                    grant.status, self.companionPort, elapsedMs, 0);
            } else if ([grant.status isEqual:@"PasswordRejected"]) {
                PLConnectionFailureDetail(@"auth", @"rejected", @"PasswordRejected", self.companionPort, elapsedMs, 0);
            } else if (![grant.status isEqual:@"PasswordRequired"] && !initialProofRecovery) {
                PLConnectionFailureDetail(@"auth",
                    [grant.status isEqual:@"Unavailable"] ? @"offline" : @"rejected",
                    grant.status.length ? grant.status : @"AuthRejected", self.companionPort, elapsedMs, 0);
                NSString *failureMessage = [grant.status isEqual:@"Declined"]
                    ? @"主机没有允许本次连接。"
                    : [grant.status isEqual:@"InviteRequired"]
                        ? @"主机的邀请已过期或不可用，请在主机重新生成邀请后再试。"
                        : @"主机未授权此设备。";
                [self fail:failureMessage]; return;
            }
            NSString *detail = unanswered ? @"未收到主机授权。可输入密码继续，或再次请求主机授权。" :
                initialProofRecovery ? @"设备身份需要重新验证。请输入连接密码，或请电脑主人授权。" :
                [grant.status isEqual:@"PasswordRejected"] ? @"密码不正确。可重试，或请电脑主人授权。" : @"输入连接密码，或请电脑主人授权。";
            if (self.challenge) {
                self.challenge(detail, ^(NSString *password, BOOL requestApproval, BOOL cancelled) {
                    if (cancelled) [self finishWithGrant:nil];
                    else [self submit:password once:requestApproval];
                });
                return;
            }
            UIAlertController *alert = [UIAlertController alertControllerWithTitle:self.host.name
                message:[NSString stringWithFormat:@"%@ · %@\n%@\n反诈骗提醒：请勿按陌生客服要求远程操作。", self.address, [self.pin substringToIndex:16], detail]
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
                NSString *password = weakAlert.textFields.firstObject.text;
                if (password.length) [self submit:password once:NO];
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
