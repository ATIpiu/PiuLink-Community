#import "PLDeviceAccess.h"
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
@property (copy) NSString *address, *pin, *secret;
@property (copy) void (^done)(MobileAccessGrant *);
@end

@implementation PLDeviceAccess
+ (BOOL)isPresentationLink:(NSString *)text {
    if (text.length > 2048) return NO;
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
+ (void)authorizeHost:(TemporaryHost *)host from:(UIViewController *)presenter completion:(void (^)(MobileAccessGrant *))completion {
    PLDeviceAccess *request = [self new];
    request.host = host;
    request.presenter = presenter;
    request.done = completion;
    request.address = [Utils addressPortStringToAddress:host.activeAddress];
    NSString *link = [PiuLinkInvite savedLink:host.uuid];
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSError *error = nil;
        MobileAccessInvite *invite = link.length ? MobileParseAccessInvite(link, &error) : nil;
        if (error || (invite && [invite.hostID caseInsensitiveCompare:host.uuid] != NSOrderedSame)) {
            [request fail:@"邀请与目标电脑不匹配。"]; return;
        }
        NSString *saved = host.serverCert.length ? MobileCertificatePin(host.serverCert, &error) : nil;
        if (error || (invite.hostKey.length && saved.length && ![saved isEqual:invite.hostKey])) {
            [request fail:@"主机身份与保存的配对记录不符。"]; return;
        }
        request.secret = invite.secret;
        request.pin = saved.length ? saved : invite.hostKey;
        if (request.pin.length) { [request submit:nil once:NO]; return; }
        request.pin = MobileReadAccessPin(request.address, &error);
        if (error || request.pin.length != 64) { [request fail:@"无法读取主机标识。"]; return; }
        dispatch_async(dispatch_get_main_queue(), ^{
            UIAlertController *dialog = [UIAlertController alertControllerWithTitle:@"首次通过 IP 连接"
                message:[NSString stringWithFormat:@"请与 %@ 的电脑首页核对主机标识 %@。", host.name, [request.pin substringToIndex:16]]
                preferredStyle:UIAlertControllerStyleAlert];
            [dialog addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:^(UIAlertAction *a){ completion(nil); }]];
            [dialog addAction:[UIAlertAction actionWithTitle:@"标识一致" style:UIAlertActionStyleDefault handler:^(UIAlertAction *a){ [request submit:nil once:NO]; }]];
            [presenter presentViewController:dialog animated:YES completion:nil];
        });
    });
}
- (void)fail:(NSString *)message {
    dispatch_async(dispatch_get_main_queue(), ^{
        UIAlertController *alert = [UIAlertController alertControllerWithTitle:@"连接未完成" message:message preferredStyle:UIAlertControllerStyleAlert];
        [alert addAction:[UIAlertAction actionWithTitle:@"好" style:UIAlertActionStyleCancel handler:^(UIAlertAction *action){ self.done(nil); }]];
        [self.presenter presentViewController:alert animated:YES completion:nil];
    });
}
- (void)submit:(NSString *)password once:(BOOL)once {
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        NSError *error = nil;
        MobileAccessGrant *grant = MobileAuthorizeDevice(self.address, self.pin, [CryptoManager readCertFromFile],
            [CryptoManager readKeyFromFile], [PLDeviceSigner new], UIDevice.currentDevice.name, password, self.secret, once, &error);
        dispatch_async(dispatch_get_main_queue(), ^{
            if (error) { [self fail:@"设备授权失败。请确认主机可达并已解锁此设备。"]; return; }
            if ([grant.status isEqual:@"Authorized"] && grant.certificate.length && grant.permit.length) {
                if (self.host.serverCert.length && ![self.host.serverCert isEqual:grant.certificate]) {
                    [self fail:@"配对期间主机证书已改变。"]; return;
                }
                [NSUserDefaults.standardUserDefaults setBool:YES forKey:[PLDeviceAccess marker:self.host]];
                self.done(grant); return;
            }
            BOOL unanswered = [grant.status isEqual:@"ApprovalTimedOut"] || [grant.status isEqual:@"ApprovalInterrupted"];
            if (!unanswered && ![grant.status isEqual:@"PasswordRequired"] && ![grant.status isEqual:@"PasswordRejected"]) {
                [self fail:[grant.status isEqual:@"Declined"] ? @"主机没有允许本次连接。" : @"主机未授权此设备。"]; return;
            }
            NSString *detail = unanswered ? @"未收到主机授权。可输入密码继续，或再次请求主机授权。" :
                [grant.status isEqual:@"PasswordRejected"] ? @"密码不正确。可重试，或请电脑主人授权。" : @"输入连接密码，或请电脑主人授权。";
            UIAlertController *alert = [UIAlertController alertControllerWithTitle:self.host.name
                message:[NSString stringWithFormat:@"%@ · %@\n%@\n反诈骗提醒：请勿按陌生客服要求远程操作。", self.address, [self.pin substringToIndex:16], detail]
                preferredStyle:UIAlertControllerStyleAlert];
            [alert addTextFieldWithConfigurationHandler:^(UITextField *field){
                field.secureTextEntry = YES;
                field.placeholder = @"连接密码";
                field.accessibilityIdentifier = @"piulink.connectionPassword";
            }];
            __weak UIAlertController *weakAlert = alert;
            [alert addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:^(UIAlertAction *a){ self.done(nil); }]];
            [alert addAction:[UIAlertAction actionWithTitle:@"请求主机授权" style:UIAlertActionStyleDefault handler:^(UIAlertAction *a){ [self submit:nil once:YES]; }]];
            UIAlertAction *usePassword = [UIAlertAction actionWithTitle:@"使用密码" style:UIAlertActionStyleDefault handler:^(UIAlertAction *a){
                NSString *password = weakAlert.textFields.firstObject.text;
                if (password.length) [self submit:password once:NO];
            }];
            UITextField *passwordField = alert.textFields.firstObject;
            usePassword.enabled = NO;
            __weak UIAlertAction *weakUsePassword = usePassword;
            __weak UITextField *weakPasswordField = passwordField;
            [passwordField addAction:[UIAction actionWithHandler:^(__kindof UIAction *action){
                weakUsePassword.enabled = weakPasswordField.text.length > 0;
            }] forControlEvents:UIControlEventEditingChanged];
            [alert addAction:usePassword];
            [self.presenter presentViewController:alert animated:YES completion:nil];
        });
    });
}
@end
