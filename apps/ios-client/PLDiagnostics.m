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
static BOOL isPriorityEventDict(NSDictionary *dict) {
    if (![dict isKindOfClass:NSDictionary.class]) return NO;
    NSString *level = [dict[@"level"] isKindOfClass:NSString.class] ? dict[@"level"] : nil;
    if ([level isEqualToString:@"error"] || [level isEqualToString:@"warning"]) return YES;
    NSString *code = [dict[@"code"] isKindOfClass:NSString.class] ? dict[@"code"] : @"";
    return [code hasPrefix:@"connect."]
        || [code hasPrefix:@"crash."]
        || [code hasPrefix:@"exit."]
        || [code hasSuffix:@".error"]
        || [code hasSuffix:@"_failed"]
        || [code hasSuffix:@".failed"]
        || [code hasSuffix:@"_unhandled"];
}

static void removeLowestPriorityEvent(NSMutableArray *events) {
    for (NSUInteger i = 0; i < events.count; i++) {
        if (!isPriorityEventDict(events[i])) {
            [events removeObjectAtIndex:i];
            return;
        }
    }
    if (events.count > 0) {
        [events removeObjectAtIndex:0];
    }
}

static void appendEvents(NSArray *events) {
    @synchronized (PLReporter.class) {
        NSUserDefaults *store = NSUserDefaults.standardUserDefaults;
        NSMutableArray *saved = [([store arrayForKey:EventsKey] ?: @[]) mutableCopy];
        [saved addObjectsFromArray:events];
        while (saved.count > 64) {
            removeLowestPriorityEvent(saved);
        }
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

static NSString *sanitizeSymbol(NSString *raw, NSString *fallback) {
    if (!raw.length) return fallback;
    NSMutableString *out = [NSMutableString stringWithCapacity:MIN(raw.length, (NSUInteger)159)];
    BOOL lastDot = NO;
    for (NSUInteger i = 0; i < raw.length && out.length < 159; i++) {
        unichar ch = [raw characterAtIndex:i];
        BOOL validBody = (ch >= 'A' && ch <= 'Z') || (ch >= 'a' && ch <= 'z') ||
            (ch >= '0' && ch <= '9') || ch == '_' || ch == '$' || ch == '.';
        if (!validBody) {
            if (out.length > 0 && !lastDot && out.length < 159) {
                [out appendString:@"."];
                lastDot = YES;
            }
            continue;
        }
        if (out.length == 0 && ((ch >= '0' && ch <= '9') || ch == '.')) continue;
        [out appendFormat:@"%C", ch];
        lastDot = (ch == '.');
    }
    while (out.length > 0 && [out characterAtIndex:out.length - 1] == '.') {
        [out deleteCharactersInRange:NSMakeRange(out.length - 1, 1)];
    }
    return out.length > 0 ? out : fallback;
}

static BOOL isValidVersionString(NSString *version) {
    return version.length > 0 &&
        [version rangeOfString:@"^[0-9]{1,4}\\.[0-9]{1,4}\\.[0-9]{1,5}$" options:NSRegularExpressionSearch].location != NSNotFound;
}

static NSUncaughtExceptionHandler *previousExceptionHandler = NULL;

static void PLUncaughtExceptionHandler(NSException *exception) {
    @try {
        long long time = nowSeconds();
        NSMutableArray *rows = [NSMutableArray array];
        NSMutableDictionary *entry = [@{
            @"time": @(time),
            @"code": @"crash.exception",
            @"symbol": sanitizeSymbol(exception.name, @"NSException")
        } mutableCopy];
        NSString *version = [NSBundle.mainBundle objectForInfoDictionaryKey:@"CFBundleShortVersionString"];
        if (isValidVersionString(version)) entry[@"build"] = version;
        [rows addObject:entry];
        NSArray<NSString *> *frames = exception.callStackSymbols;
        for (NSUInteger i = 0; i < frames.count && rows.count < 11; i++) {
            NSString *sym = sanitizeSymbol(frames[i], nil);
            if (sym.length > 0) {
                [rows addObject:@{@"time": @(time), @"code": @"crash.frame", @"symbol": sym, @"value": @0}];
            }
        }
        appendEvents(rows);
        // Avoid [NSUserDefaults synchronize] inside the crash handler to prevent deadlocks.
    } @catch (__unused NSException *ignored) { }
    if (previousExceptionHandler) previousExceptionHandler(exception);
}

static NSString *reasonForErrorCode(int errorCode) {
    switch (errorCode) {
        case -400:
        case -1:
            return @"protocol";
        case 401:
        case 403:
            return @"rejected";
        case 404:
            return @"offline";
        case 60:
        case 110:
            return @"timeout";
        case 61:
        case 111:
            return @"refused";
        case 51:
        case 65:
            return @"unreachable";
        default:
            return @"unknown";
    }
}

static NSString *validatedReason(NSString *reason) {
    static NSSet<NSString *> *allowed;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        allowed = [NSSet setWithArray:@[
            @"timeout", @"tls", @"dns", @"refused", @"offline",
            @"unreachable", @"unknown", @"invalid", @"protocol", @"rejected",
            @"cancelled", @"permission", @"busy", @"unsupported", @"codec",
            @"display", @"audio", @"service", @"nat", @"proxy", @"crash", @"not_installed"
        ]];
    });
    return (reason.length && [allowed containsObject:reason]) ? reason : @"unknown";
}

static BOOL isValidTimestamp(long long time) {
    return time >= 946684800LL && time <= 4102444800LL;
}

static BOOL isAllowedConnectCode(NSString *code) {
    static NSSet<NSString *> *allowed;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        allowed = [NSSet setWithArray:@[
            @"connect.resolve", @"connect.host", @"connect.pair", @"connect.signal",
            @"connect.p2p", @"connect.probe", @"connect.rtsp", @"connect.control",
            @"connect.video", @"connect.audio", @"connect.input", @"connect.stream",
            @"connect.ended", @"connect.auth", @"connect.frame"
        ]];
    });
    return code.length > 0 && [allowed containsObject:code];
}

void PLConnectionFailureDetail(NSString *stage, NSString *reason, NSString *symbol, int port, int elapsedMs, int errorCode) {
    if (!stage.length) return;
    NSString *code = [@"connect." stringByAppendingString:stage];
    if (!isAllowedConnectCode(code)) return;
    NSMutableDictionary *entry = [@{
        @"time": @(nowSeconds()),
        @"code": code,
        @"level": @"error",
        @"reason": validatedReason(reason),
    } mutableCopy];
    NSString *cleanSym = sanitizeSymbol(symbol, nil);
    if (cleanSym.length > 0) entry[@"symbol"] = cleanSym;
    if (port > 0 && port <= 65535) entry[@"port"] = @(port);
    if (elapsedMs >= 0 && elapsedMs <= 86400000) entry[@"elapsedMs"] = @(elapsedMs);
    if (errorCode != 0) entry[@"value"] = @(errorCode);
    appendEvents(@[entry]);
}

void PLConnectionFailed(NSString *stage, int errorCode) {
    PLConnectionFailureDetail(stage, reasonForErrorCode(errorCode), nil, 0, -1, errorCode);
}

static PLReporter *reporter;
void PLStartDiagnostics(void) {
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        previousExceptionHandler = NSGetUncaughtExceptionHandler();
        NSSetUncaughtExceptionHandler(&PLUncaughtExceptionHandler);
        reporter = [PLReporter new];
        [MXMetricManager.sharedManager addSubscriber:reporter];
    });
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

static NSString *sanitizeDiagnosticDescription(NSString *input) {
    if (!input.length) return @"";
    NSMutableString *clean = [NSMutableString stringWithCapacity:input.length];
    for (NSUInteger i = 0; i < input.length; i++) {
        unichar ch = [input characterAtIndex:i];
        if ((ch < 0x20 && ch != '\n' && ch != '\r' && ch != '\t') || ch == 0x7f) {
            continue;
        }
        [clean appendFormat:@"%C", ch];
    }
    NSArray<NSArray<NSString *> *> *rules = @[
        @[@"(?i)(?:https?|piulink|rtsp|ws|wss)://[^\\s\"'<>]+", @"[url]"],
        @[@"(?i)\\bBearer\\s+[A-Za-z0-9._~+/=-]{8,}", @"Bearer [redacted]"],
        @[@"(?i)(\"(?:password|passwd|pwd|secret|token|permit|pin|code|session|sig|key|auth|authorization|bearer|invite|apikey|api_key)\"\\s*:\\s*\")(?:[^\"\\\\]|\\\\.)*\"", @"$1[redacted]\""],
        @[@"(?i)([?&])(password|passwd|pwd|secret|token|permit|pin|code|session|sig|key|auth|invite|apikey|api_key)=[^\\s&#\"']*", @"$1$2=[redacted]"],
        @[@"(?i)\\b(password|passwd|pwd|secret|token|permit|pin|code|session|sig|key|auth|authorization|bearer|invite|apikey|api_key)\\s*([:=])\\s*[^\\s,;\"'&]+", @"$1$2[redacted]"],
        @[@"\\b(?:\\d{1,3}\\.){3}\\d{1,3}(?::\\d{1,5})?\\b", @"[ip]"],
        @[@"(?i)\\b(?:[0-9a-f]{0,4}:){2,7}[0-9a-f]{0,4}(?:%[a-z0-9._-]+)?\\b", @"[ip]"],
        @[@"(?:/Users/|/var/mobile/|/private/var/)[^\\s\"']+", @"[path]"],
    ];
    NSString *out = clean;
    for (NSArray<NSString *> *rule in rules) {
        NSRegularExpression *re = [NSRegularExpression regularExpressionWithPattern:rule[0] options:0 error:nil];
        if (re) {
            out = [re stringByReplacingMatchesInString:out options:0 range:NSMakeRange(0, out.length) withTemplate:rule[1]];
        }
    }
    return [out stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
}

static BOOL diagnosticUploadInFlight = NO;

static UIViewController *topPresenterFor(UIViewController *owner) {
    UIViewController *top = owner;
    while (top.presentedViewController && !top.presentedViewController.isBeingDismissed) {
        top = top.presentedViewController;
    }
    return top;
}

static NSString *sanitizeEventDetail(NSString *raw) {
    if (!raw.length) return nil;
    NSString *cleaned = sanitizeDiagnosticDescription(raw);
    cleaned = [[cleaned componentsSeparatedByCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet]
        componentsJoinedByString:@" "];
    while ([cleaned containsString:@"  "]) {
        cleaned = [cleaned stringByReplacingOccurrencesOfString:@"  " withString:@" "];
    }
    cleaned = [cleaned stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet];
    if (!cleaned.length) return nil;
    if (cleaned.length > 240) {
        NSRange last = [cleaned rangeOfComposedCharacterSequenceAtIndex:239];
        NSUInteger end = NSMaxRange(last) <= 240 ? 240 : last.location;
        cleaned = [cleaned substringToIndex:end];
    }
    return cleaned.length > 0 ? cleaned : nil;
}

static NSMutableArray *sanitizeEventsForUpload(NSArray *rawEvents) {
    NSMutableArray *clean = [NSMutableArray array];
    NSUInteger priorityCount = 0;
    NSString *lastErrSummary = @"none";
    for (id item in rawEvents) {
        if (![item isKindOfClass:NSDictionary.class]) continue;
        NSDictionary *dict = (NSDictionary *)item;
        NSString *code = [dict[@"code"] isKindOfClass:NSString.class] ? dict[@"code"] : nil;
        NSNumber *timeNum = [dict[@"time"] isKindOfClass:NSNumber.class] ? dict[@"time"] : nil;
        if (!code.length || !timeNum || !isValidTimestamp(timeNum.longLongValue)) continue;

        BOOL isConnect = isAllowedConnectCode(code);
        BOOL isStreamOrNet = [code hasPrefix:@"stream."] || [code hasPrefix:@"p2p."] || [code hasPrefix:@"pair."];
        BOOL isCrash = [code isEqualToString:@"crash.exception"] || [code isEqualToString:@"crash.frame"];
        BOOL isNativeFrame = [code isEqualToString:@"crash.native_frame"];
        BOOL isOtherAllowed = [code isEqualToString:@"app.start"] || [code isEqualToString:@"crash.signal"]
            || [code isEqualToString:@"diag.snapshot"] || [code isEqualToString:@"app.error"];
        if (!isConnect && !isStreamOrNet && !isCrash && !isNativeFrame && !isOtherAllowed) continue;

        // Collapse consecutive app.start events so they don't drown out real failures.
        if ([code isEqualToString:@"app.start"] && clean.count > 0) {
            NSMutableDictionary *prev = clean.lastObject;
            if ([prev[@"code"] isEqualToString:@"app.start"]) {
                prev[@"time"] = @(timeNum.longLongValue);
                NSNumber *prevVal = [prev[@"value"] isKindOfClass:NSNumber.class] ? prev[@"value"] : @1;
                prev[@"value"] = @(MIN(1000000, prevVal.intValue + 1));
                continue;
            }
        }

        NSMutableDictionary *entry = [@{ @"time": @(timeNum.longLongValue), @"code": code } mutableCopy];
        NSString *level = [dict[@"level"] isKindOfClass:NSString.class] ? dict[@"level"] : nil;
        if ([level isEqualToString:@"debug"] || [level isEqualToString:@"info"]
            || [level isEqualToString:@"warning"] || [level isEqualToString:@"error"]) {
            entry[@"level"] = level;
        }
        if (isConnect) {
            entry[@"level"] = @"error";
            NSString *reason = [dict[@"reason"] isKindOfClass:NSString.class] ? dict[@"reason"] : nil;
            if (reason.length) entry[@"reason"] = validatedReason(reason);
            NSString *sym = [dict[@"symbol"] isKindOfClass:NSString.class] ? sanitizeSymbol(dict[@"symbol"], nil) : nil;
            if (sym.length > 0) entry[@"symbol"] = sym;
            NSNumber *port = [dict[@"port"] isKindOfClass:NSNumber.class] ? dict[@"port"] : nil;
            if (port && port.intValue > 0 && port.intValue <= 65535) entry[@"port"] = @(port.intValue);
            NSNumber *elapsed = [dict[@"elapsedMs"] isKindOfClass:NSNumber.class] ? dict[@"elapsedMs"] : nil;
            if (elapsed && elapsed.intValue >= 0 && elapsed.intValue <= 86400000) entry[@"elapsedMs"] = @(elapsed.intValue);
            NSNumber *val = [dict[@"value"] isKindOfClass:NSNumber.class] ? dict[@"value"] : nil;
            if (val && val.longLongValue >= INT32_MIN && val.longLongValue <= INT32_MAX) entry[@"value"] = @(val.intValue);
        } else if (isStreamOrNet) {
            NSString *reason = [dict[@"reason"] isKindOfClass:NSString.class] ? dict[@"reason"] : nil;
            if (reason.length) entry[@"reason"] = validatedReason(reason);
            NSString *sym = [dict[@"symbol"] isKindOfClass:NSString.class] ? sanitizeSymbol(dict[@"symbol"], nil) : nil;
            if (sym.length > 0) entry[@"symbol"] = sym;
            NSNumber *port = [dict[@"port"] isKindOfClass:NSNumber.class] ? dict[@"port"] : nil;
            if (port && port.intValue > 0 && port.intValue <= 65535) entry[@"port"] = @(port.intValue);
            NSNumber *elapsed = [dict[@"elapsedMs"] isKindOfClass:NSNumber.class] ? dict[@"elapsedMs"] : nil;
            if (elapsed && elapsed.intValue >= 0 && elapsed.intValue <= 86400000) entry[@"elapsedMs"] = @(elapsed.intValue);
            NSNumber *val = [dict[@"value"] isKindOfClass:NSNumber.class] ? dict[@"value"] : nil;
            if (val && val.longLongValue >= 0 && val.longLongValue <= 1000000) entry[@"value"] = @(val.intValue);
        } else if (isNativeFrame) {
            NSString *sym = [dict[@"symbol"] isKindOfClass:NSString.class] ? dict[@"symbol"] : nil;
            if (![sym isEqualToString:@"ios_app"]) continue;
            entry[@"symbol"] = sym;
            NSNumber *val = [dict[@"value"] isKindOfClass:NSNumber.class] ? dict[@"value"] : nil;
            if (val && val.longLongValue >= 0 && val.longLongValue <= INT32_MAX) entry[@"value"] = @(val.intValue);
        } else {
            if (isCrash || [code isEqualToString:@"app.error"]) {
                NSString *sym = [dict[@"symbol"] isKindOfClass:NSString.class] ? sanitizeSymbol(dict[@"symbol"], nil) : nil;
                if (sym.length > 0) entry[@"symbol"] = sym;
                NSString *build = [dict[@"build"] isKindOfClass:NSString.class] ? dict[@"build"] : nil;
                if (isValidVersionString(build)) entry[@"build"] = build;
            }
            NSNumber *val = [dict[@"value"] isKindOfClass:NSNumber.class] ? dict[@"value"] : nil;
            if (val && val.longLongValue >= 0 && val.longLongValue <= 1000000) entry[@"value"] = @(val.intValue);
        }
        NSString *detail = [dict[@"detail"] isKindOfClass:NSString.class] ? sanitizeEventDetail(dict[@"detail"]) : nil;
        if (detail.length > 0) entry[@"detail"] = detail;
        if (isPriorityEventDict(entry)) {
            priorityCount++;
            NSMutableString *s = [NSMutableString stringWithString:code];
            if (entry[@"reason"]) [s appendFormat:@" reason=%@", entry[@"reason"]];
            if (entry[@"symbol"]) [s appendFormat:@" sym=%@", entry[@"symbol"]];
            if (entry[@"detail"]) [s appendFormat:@" %@", entry[@"detail"]];
            lastErrSummary = s;
        }
        [clean addObject:entry];
    }
    NSString *snapDetail = sanitizeEventDetail([NSString stringWithFormat:@"events=%lu priority=%lu last_err=(%@)",
        (unsigned long)clean.count, (unsigned long)priorityCount, lastErrSummary]);
    NSMutableDictionary *snap = [@{ @"time": @(nowSeconds()), @"code": @"diag.snapshot", @"level": @"info" } mutableCopy];
    if (snapDetail.length > 0) snap[@"detail"] = snapDetail;
    [clean addObject:snap];
    while (clean.count > 96) {
        removeLowestPriorityEvent(clean);
    }
    return clean;
}

static void sendUploadRequest(NSURLRequest *req, NSUInteger attemptsLeft,
                              void (^completion)(BOOL accepted, NSString *idText, NSInteger statusCode, NSString *detail)) {
    NSURLSessionConfiguration *cfg = NSURLSessionConfiguration.ephemeralSessionConfiguration;
    cfg.HTTPShouldSetCookies = NO;
    cfg.URLCredentialStorage = nil;
    cfg.timeoutIntervalForResource = 18;
    NSURLSession *session = [NSURLSession sessionWithConfiguration:cfg delegate:reporter delegateQueue:nil];
    [[session dataTaskWithRequest:req completionHandler:^(NSData *data, NSURLResponse *response, NSError *error) {
        NSInteger status = [response isKindOfClass:NSHTTPURLResponse.class] ? [(NSHTTPURLResponse *)response statusCode] : 0;
        BOOL transient = error != nil || status == 502 || status == 503 || status == 504;
        if (transient && attemptsLeft > 1) {
            sendUploadRequest(req, attemptsLeft - 1, completion);
            return;
        }
        NSString *idText = data.length == 20 ? [[NSString alloc] initWithData:data encoding:NSASCIIStringEncoding] : nil;
        BOOL accepted = !error && status == 201 &&
            idText.length == 20 && [idText rangeOfString:@"^[a-f0-9]{20}$" options:NSRegularExpressionSearch].location != NSNotFound;
        NSString *detail = nil;
        if (!accepted) {
            if (status == 0 && error.localizedDescription.length > 0) {
                detail = error.localizedDescription;
            } else if (status == 400 && data.length > 0) {
                NSString *bodyText = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
                bodyText = [bodyText stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
                if (bodyText.length > 200) {
                    bodyText = [bodyText substringToIndex:200];
                }
                if (bodyText.length > 0) {
                    detail = bodyText;
                }
            }
        }
        completion(accepted, idText, status, detail);
    }] resume];
    [session finishTasksAndInvalidate];
}

static void showUploadForm(UIViewController *owner, NSString *draft) {
    UIViewController *presenter = topPresenterFor(owner);
    if (!presenter.viewIfLoaded.window || presenter.presentedViewController || diagnosticUploadInFlight) return;
    UIAlertController *confirm = [UIAlertController alertControllerWithTitle:@"上传诊断日志？"
        message:@"用了什么设备和功能？当时做了什么？遇到了什么？\n例如：iPad 打开 P2P 邀请，切换网络后提示连接超时。\n描述与系统版本、架构和 CPU 核心数随日志摘要发送，请勿填写密码、配对码或私人邀请链接。"
        preferredStyle:UIAlertControllerStyleAlert];
    [confirm addTextFieldWithConfigurationHandler:^(UITextField *field) {
        field.placeholder = @"问题描述（可选，最多 500 字）";
        field.accessibilityLabel = @"问题描述";
        field.text = draft;
    }];
    __weak UIAlertController *form = confirm;
    __weak UIViewController *weakOwner = owner;
    [confirm addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:nil]];
    [confirm addAction:[UIAlertAction actionWithTitle:@"上传" style:UIAlertActionStyleDefault handler:^(UIAlertAction *action) {
        UIViewController *strongOwner = weakOwner;
        if (!strongOwner || diagnosticUploadInFlight) return;
        NSString *entered = form.textFields.firstObject.text ?: @"";
        NSString *description = sanitizeDiagnosticDescription(entered);
        if (description.length > 500) {
            UIAlertController *tooLong = [UIAlertController alertControllerWithTitle:@"无法上传"
                message:@"请将描述控制在 500 字以内。" preferredStyle:UIAlertControllerStyleAlert];
            [tooLong addAction:[UIAlertAction actionWithTitle:@"返回编辑" style:UIAlertActionStyleDefault handler:^(UIAlertAction *retry) {
                UIViewController *retryOwner = weakOwner;
                if (retryOwner) showUploadForm(retryOwner, entered);
            }]];
            dispatch_async(dispatch_get_main_queue(), ^{
                UIViewController *target = topPresenterFor(weakOwner);
                if (target.viewIfLoaded.window && !target.presentedViewController) {
                    [target presentViewController:tooLong animated:YES completion:nil];
                }
            });
            return;
        }
        NSMutableArray *events;
        @synchronized (PLReporter.class) {
            events = sanitizeEventsForUpload([NSUserDefaults.standardUserDefaults arrayForKey:EventsKey] ?: @[]);
        }
        NSString *rawVersion = [NSBundle.mainBundle objectForInfoDictionaryKey:@"CFBundleShortVersionString"];
        NSString *version = isValidVersionString(rawVersion) ? rawVersion : @"0.0.0";
        NSMutableDictionary *payload = [@{@"schema":@1, @"platform":@"ios", @"version":version, @"events":events} mutableCopy];
        payload[@"description"] = descriptionWithEnvironment(description);
        NSMutableURLRequest *req = [NSMutableURLRequest requestWithURL:
            [NSURL URLWithString:@"https://47.93.41.226:8443/piulink/v1/diagnostics"]];
        req.HTTPMethod = @"POST";
        req.HTTPBody = [NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
        while (req.HTTPBody && req.HTTPBody.length > 32768 && events.count > 1) {
            removeLowestPriorityEvent(events);
            payload[@"events"] = events;
            req.HTTPBody = [NSJSONSerialization dataWithJSONObject:payload options:0 error:nil];
        }
        if (!req.HTTPBody || req.HTTPBody.length > 32768) {
            UIAlertController *tooLong = [UIAlertController alertControllerWithTitle:@"无法上传"
                message:@"请将描述控制在 500 字以内，并缩短描述以符合报告大小限制。" preferredStyle:UIAlertControllerStyleAlert];
            [tooLong addAction:[UIAlertAction actionWithTitle:@"返回编辑" style:UIAlertActionStyleDefault handler:^(UIAlertAction *retry) {
                UIViewController *retryOwner = weakOwner;
                if (retryOwner) showUploadForm(retryOwner, entered);
            }]];
            dispatch_async(dispatch_get_main_queue(), ^{
                UIViewController *target = topPresenterFor(weakOwner);
                if (target.viewIfLoaded.window && !target.presentedViewController) {
                    [target presentViewController:tooLong animated:YES completion:nil];
                }
            });
            return;
        }
        diagnosticUploadInFlight = YES;
        UIViewController *uploadOwner = weakOwner;
        UIActivityIndicatorView *spinner = [[UIActivityIndicatorView alloc] initWithActivityIndicatorStyle:UIActivityIndicatorViewStyleMedium];
        spinner.accessibilityLabel = @"正在上传诊断日志";
        spinner.translatesAutoresizingMaskIntoConstraints = NO;
        if (uploadOwner.viewIfLoaded.window) {
            [uploadOwner.view addSubview:spinner];
            [NSLayoutConstraint activateConstraints:@[
                [spinner.centerXAnchor constraintEqualToAnchor:uploadOwner.view.centerXAnchor],
                [spinner.centerYAnchor constraintEqualToAnchor:uploadOwner.view.centerYAnchor],
            ]];
            [spinner startAnimating];
        }
        [req setValue:@"application/json" forHTTPHeaderField:@"Content-Type"];
        sendUploadRequest(req, 2, ^(BOOL accepted, NSString *idText, NSInteger statusCode, NSString *detail) {
            dispatch_async(dispatch_get_main_queue(), ^{
                diagnosticUploadInFlight = NO;
                [spinner stopAnimating];
                [spinner removeFromSuperview];
                UIViewController *current = weakOwner;
                if (!current.viewIfLoaded.window || current.isBeingDismissed || current.presentedViewController ||
                    (current.navigationController && current.navigationController.visibleViewController != current)) return;
                NSString *failureMessage = statusCode == 429
                    ? @"提交过于频繁，请稍后重试，本机记录已保留。"
                    : (statusCode == 400 && detail.length > 0
                        ? [NSString stringWithFormat:@"服务器拒绝了报告（HTTP 400：%@），请稍后重试，本机记录已保留。", detail]
                        : (statusCode > 0
                            ? [NSString stringWithFormat:@"服务器返回 HTTP %ld，请稍后重试，本机记录已保留。", (long)statusCode]
                            : (detail.length > 0
                                ? [NSString stringWithFormat:@"%@，请稍后重试，本机记录已保留。", detail]
                                : @"请稍后重试，本机记录已保留。")));
                UIAlertController *result = [UIAlertController alertControllerWithTitle:accepted ? @"上传成功" : @"上传失败"
                    message:accepted ? [@"报告编号  " stringByAppendingString:idText] : failureMessage
                    preferredStyle:UIAlertControllerStyleAlert];
                [result addAction:[UIAlertAction actionWithTitle:accepted ? @"好" : @"关闭" style:UIAlertActionStyleCancel handler:nil]];
                if (!accepted) {
                    [result addAction:[UIAlertAction actionWithTitle:@"返回重试" style:UIAlertActionStyleDefault handler:^(UIAlertAction *retry) {
                        UIViewController *retryOwner = weakOwner;
                        if (retryOwner) showUploadForm(retryOwner, entered);
                    }]];
                }
                UIViewController *target = topPresenterFor(weakOwner);
                if (target.viewIfLoaded.window && !target.presentedViewController) {
                    [target presentViewController:result animated:YES completion:nil];
                }
            });
        });
    }]];
    [presenter presentViewController:confirm animated:YES completion:nil];
}

void PLConfirmDiagnosticUpload(UIViewController *owner) {
    showUploadForm(owner, @"");
}
