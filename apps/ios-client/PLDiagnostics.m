#import "PLDiagnostics.h"
@import MetricKit;

static NSString *const EventsKey = @"PiuLinkDiagnosticEventsV1";

@interface PLReporter : NSObject <MXMetricManagerSubscriber, NSURLSessionTaskDelegate>
@end

@implementation PLReporter
- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task
        willPerformHTTPRedirection:(NSHTTPURLResponse *)response newRequest:(NSURLRequest *)request
        completionHandler:(void (^)(NSURLRequest *))completionHandler {
    completionHandler(nil);
}

static long long nowSeconds(void) {
    return (long long)NSDate.date.timeIntervalSince1970;
}
static void appendEvents(NSArray *events) {
    @synchronized (PLReporter.class) {
        NSUserDefaults *store = NSUserDefaults.standardUserDefaults;
        NSMutableArray *saved = [([store arrayForKey:EventsKey] ?: @[]) mutableCopy];
        [saved addObjectsFromArray:events];
        if (saved.count > 64) [saved removeObjectsInRange:NSMakeRange(0, saved.count - 64)];
        [store setObject:saved forKey:EventsKey];
    }
}

- (void)didReceiveDiagnosticPayloads:(NSArray<MXDiagnosticPayload *> *)payloads {
    for (MXDiagnosticPayload *payload in payloads) {
        NSNumber *time = @((long long)payload.timeStampEnd.timeIntervalSince1970);
        for (MXCrashDiagnostic *crash in payload.crashDiagnostics) {
            NSMutableArray *rows = [NSMutableArray arrayWithObject:@{
                @"time":time, @"code":@"crash.signal", @"value":@(MAX(0, MIN(255, crash.signal.intValue))) }];
            NSData *data = crash.callStackTree.JSONRepresentation;
            if (data && data.length <= 2 * 1024 * 1024) {
                NSDictionary *tree = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
                NSString *executable = [NSBundle.mainBundle objectForInfoDictionaryKey:@"CFBundleExecutable"];
                for (NSDictionary *stack in tree[@"callStacks"]) {
                    if (![stack[@"threadAttributed"] boolValue]) continue;
                    NSMutableArray *pending = [NSMutableArray arrayWithArray:stack[@"callStackRootFrames"] ?: @[]];
                    for (int visited = 0; pending.count && visited < 256 && rows.count < 17; visited++) {
                        NSDictionary *frame = pending.lastObject;
                        [pending removeLastObject];
                        NSNumber *offset = frame[@"offsetIntoBinaryTextSegment"];
                        if ([frame[@"binaryName"] isEqual:executable] && [offset isKindOfClass:NSNumber.class]
                                && offset.longLongValue >= 0 && offset.longLongValue <= INT32_MAX) {
                            [rows addObject:@{@"time":time, @"code":@"crash.native_frame",
                                              @"symbol":@"ios_app", @"value":offset}];
                        }
                        [pending addObjectsFromArray:frame[@"subFrames"] ?: @[]];
                    }
                }
            }
            appendEvents(rows);
        }
    }
}
@end

void PLConnectionFailed(NSString *stage, int errorCode) {
    appendEvents(@[@{@"time":@(nowSeconds()), @"code":[@"connect." stringByAppendingString:stage],
        @"reason":@"unknown", @"value":@(errorCode)}]);
}

static PLReporter *reporter;
void PLStartDiagnostics(void) {
    reporter = [PLReporter new];
    [MXMetricManager.sharedManager addSubscriber:reporter];
    appendEvents(@[@{@"time":@(nowSeconds()), @"code":@"app.start"}]);
}

static NSString *diagnosticEnvironment(void) {
    NSProcessInfo *info = NSProcessInfo.processInfo;
    NSOperatingSystemVersion version = info.operatingSystemVersion;
#if defined(__arm64__)
    NSString *architecture = @"arm64";
#elif defined(__x86_64__)
    NSString *architecture = @"x86_64";
#else
    NSString *architecture = @"unknown";
#endif
    return [NSString stringWithFormat:@"[env: iOS %ld.%ld.%ld %@ | %luC]",
        (long)version.majorVersion, (long)version.minorVersion, (long)version.patchVersion,
        architecture, (unsigned long)info.activeProcessorCount];
}

static NSString *descriptionWithEnvironment(NSString *description) {
    NSString *environment = diagnosticEnvironment();
    if (description.length == 0) return environment;
    NSUInteger limit = 500 - environment.length - 1;
    if (description.length > limit) {
        NSRange last = [description rangeOfComposedCharacterSequenceAtIndex:limit - 1];
        NSUInteger end = NSMaxRange(last) <= limit ? limit : last.location;
        description = [description substringToIndex:end];
    }
    return description.length == 0 ? environment : [NSString stringWithFormat:@"%@\n%@", description, environment];
}

static void showUploadForm(UIViewController *owner, NSString *draft) {
    UIAlertController *confirm = [UIAlertController alertControllerWithTitle:@"上传诊断日志？"
        message:@"用了什么设备和功能？当时做了什么？遇到了什么？\n例如：iPad 打开 P2P 邀请，切换网络后提示连接超时。\n描述与系统版本、架构和 CPU 核心数随日志摘要发送，请勿填写密码、配对码或私人邀请链接。"
        preferredStyle:UIAlertControllerStyleAlert];
    [confirm addTextFieldWithConfigurationHandler:^(UITextField *field) {
        field.placeholder = @"问题描述（可选，最多 500 字）";
        field.accessibilityLabel = @"问题描述";
        field.text = draft;
    }];
    __weak UIAlertController *form = confirm;
    [confirm addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:nil]];
    [confirm addAction:[UIAlertAction actionWithTitle:@"上传" style:UIAlertActionStyleDefault handler:^(UIAlertAction *action) {
        NSString *entered = form.textFields.firstObject.text ?: @"";
        NSString *description = [entered stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
        NSArray *events = [NSUserDefaults.standardUserDefaults arrayForKey:EventsKey] ?: @[];
        NSString *version = [NSBundle.mainBundle objectForInfoDictionaryKey:@"CFBundleShortVersionString"];
        NSMutableDictionary *payload = [@{@"schema":@1, @"platform":@"ios", @"version":version, @"events":events} mutableCopy];
        payload[@"description"] = descriptionWithEnvironment(description);
        NSMutableURLRequest *req = [NSMutableURLRequest requestWithURL:
            [NSURL URLWithString:@"https://atipiu.org:8443/piulink/v1/diagnostics"]];
        req.HTTPMethod = @"POST";
        req.HTTPBody = [NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
        if (description.length > 500 || !req.HTTPBody || req.HTTPBody.length > 16384) {
            UIAlertController *tooLong = [UIAlertController alertControllerWithTitle:@"无法上传"
                message:@"请将描述控制在 500 字以内，并缩短描述以符合报告大小限制。" preferredStyle:UIAlertControllerStyleAlert];
            [tooLong addAction:[UIAlertAction actionWithTitle:@"返回编辑" style:UIAlertActionStyleDefault handler:^(UIAlertAction *retry) {
                showUploadForm(owner, entered);
            }]];
            dispatch_async(dispatch_get_main_queue(), ^{ if (owner.view.window) [owner presentViewController:tooLong animated:YES completion:nil]; });
            return;
        }
        [req setValue:@"application/json" forHTTPHeaderField:@"Content-Type"];
        NSURLSessionConfiguration *cfg = NSURLSessionConfiguration.ephemeralSessionConfiguration;
        cfg.HTTPShouldSetCookies = NO;
        cfg.URLCredentialStorage = nil;
        cfg.timeoutIntervalForResource = 18;
        NSURLSession *session = [NSURLSession sessionWithConfiguration:cfg delegate:reporter delegateQueue:nil];
        [[session dataTaskWithRequest:req completionHandler:^(NSData *data, NSURLResponse *response, NSError *error) {
            NSString *idText = data.length == 20 ? [[NSString alloc] initWithData:data encoding:NSASCIIStringEncoding] : nil;
            BOOL accepted = !error && [(NSHTTPURLResponse *)response statusCode] == 201 &&
                idText.length == 20 && [idText rangeOfString:@"^[a-f0-9]{20}$" options:NSRegularExpressionSearch].location != NSNotFound;
            dispatch_async(dispatch_get_main_queue(), ^{
                UIAlertController *result = [UIAlertController alertControllerWithTitle:accepted ? @"上传成功" : @"上传失败"
                    message:accepted ? [@"报告编号  " stringByAppendingString:idText] : @"请稍后重试，本机记录已保留。"
                    preferredStyle:UIAlertControllerStyleAlert];
                [result addAction:[UIAlertAction actionWithTitle:accepted ? @"好" : @"关闭" style:UIAlertActionStyleCancel handler:nil]];
                if (!accepted) {
                    [result addAction:[UIAlertAction actionWithTitle:@"返回重试" style:UIAlertActionStyleDefault handler:^(UIAlertAction *retry) {
                        showUploadForm(owner, entered);
                    }]];
                }
                if (owner.view.window) [owner presentViewController:result animated:YES completion:nil];
            });
        }] resume];
        [session finishTasksAndInvalidate];
    }]];
    [owner presentViewController:confirm animated:YES completion:nil];
}

void PLConfirmDiagnosticUpload(UIViewController *owner) {
    showUploadForm(owner, @"");
}
