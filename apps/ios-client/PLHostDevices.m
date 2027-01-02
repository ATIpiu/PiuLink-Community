#import "PLHostDevices.h"
#import "HttpManager.h"
#import "ServerInfoResponse.h"
#import "PLMobileBridge.h"
@import AVFoundation;
@import AudioToolbox;
@import Network;
@import Security;

// The existing GameStream credential loader returns a retained identity from its own PKCS#12.
@interface HttpManager (PLPairedIdentity)
- (SecIdentityRef)getClientCertificate;
@end

NSArray<NSString *> *PLAvailableGamepads(ServerInfoResponse *info) {
    if (!info.authenticated || ![info isStatusOk] || ![[info getStringTag:@"PairStatus"] isEqualToString:@"1"]) return @[];
    NSArray *reported = [[info getStringTag:@"PiuLinkGamepadModes"] componentsSeparatedByString:@","];
    NSMutableArray *modes = [NSMutableArray array];
    for (NSString *value in @[@"ds5", @"ds4", @"x360"]) if ([reported containsObject:value]) [modes addObject:value];
    return modes;
}

static NSString *PLGamepadKey(NSData *certificate) {
    NSString *pin = certificate.length ? MobileCertificatePin(certificate, nil) : nil;
    return pin.length == 64 ? [@"PiuLink.HostGamepad." stringByAppendingString:pin] : nil;
}

static NSString *PLHostDeviceMode(NSString *hostUUID, NSString *name) {
    if (!hostUUID.length) return nil;
    NSString *key = [@"PiuLink.HostStreamPrefs." stringByAppendingString:hostUUID.lowercaseString];
    id mode = [NSUserDefaults.standardUserDefaults dictionaryForKey:key][name];
    return [mode isKindOfClass:NSString.class] ? mode : nil;
}

NSString *PLRequestedGamepadForHost(NSData *certificate, NSArray<NSString *> *available, NSString *hostUUID) {
    NSString *mode = PLHostDeviceMode(hostUUID, @"hostGamepadMode");
    if (!mode) {
        NSString *key = PLGamepadKey(certificate);
        NSString *choice = key ? [NSUserDefaults.standardUserDefaults stringForKey:key] : nil;
        if (key && [NSUserDefaults.standardUserDefaults doubleForKey:@"PiuLink.HostGamepadModeUpdated"] >
            [NSUserDefaults.standardUserDefaults doubleForKey:[key stringByAppendingString:@".updated"]]) choice = nil;
        if ([choice isEqualToString:@"default"]) return nil;
        if (choice && [available containsObject:choice]) return choice;
        mode = [NSUserDefaults.standardUserDefaults stringForKey:@"PiuLink.HostGamepadMode"];
    }
    if ([mode isEqualToString:@"xbox"]) mode = @"x360";
    if ([mode isEqualToString:@"ps"]) {
        // Preserve the previous automatic PlayStation preference.
        mode = [available containsObject:@"ds5"] ? @"ds5" : @"ds4";
    }
    return mode && [available containsObject:mode] ? mode : nil;
}

NSString *PLRequestedGamepad(NSData *certificate, NSArray<NSString *> *available) {
    return PLRequestedGamepadForHost(certificate, available, nil);
}

static void PLAnchor(UIAlertController *sheet, UIViewController *owner, UIView *source) {
    UIView *anchor = source ?: owner.view;
    sheet.popoverPresentationController.sourceView = anchor;
    sheet.popoverPresentationController.sourceRect = CGRectMake(CGRectGetMidX(anchor.bounds), CGRectGetMidY(anchor.bounds), 1, 1);
}

void PLChooseGamepad(UIViewController *owner, UIView *source, NSData *certificate, NSArray<NSString *> *available) {
    if (!owner.viewIfLoaded.window || owner.presentedViewController) return;
    NSString *key = PLGamepadKey(certificate);
    if (!key) return;
    UIAlertController *sheet = [UIAlertController alertControllerWithTitle:@"主机手柄"
        message:available.count ? @"选择将在下次启动或恢复串流时生效。" : @"这台主机使用默认手柄。"
        preferredStyle:UIAlertControllerStyleActionSheet];
    NSDictionary *names = @{@"default": @"主机默认", @"ds5": @"DualSense（USB/IP）", @"ds4": @"DualShock 4", @"x360": @"Xbox 360"};
    NSString *selected = PLRequestedGamepad(certificate, available) ?: @"default";
    for (NSString *mode in [@[@"default"] arrayByAddingObjectsFromArray:available]) {
        NSString *title = [mode isEqual:selected] ? [names[mode] stringByAppendingString:@" ✓"] : names[mode];
        [sheet addAction:[UIAlertAction actionWithTitle:title style:UIAlertActionStyleDefault handler:^(UIAlertAction *action) {
            [NSUserDefaults.standardUserDefaults setObject:mode forKey:key];
            [NSUserDefaults.standardUserDefaults setDouble:NSDate.date.timeIntervalSince1970 forKey:[key stringByAppendingString:@".updated"]];
        }]];
    }
    [sheet addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:nil]];
    PLAnchor(sheet, owner, source);
    [owner presentViewController:sheet animated:YES completion:nil];
}

// All synchronous I/O below runs on the microphone worker. Network callbacks use a separate queue.
@interface PLMicWire : NSObject
@property (atomic, strong) nw_connection_t connection;
@property (atomic) BOOL cancelled;
@property (nonatomic, strong) NSMutableData *pending;
- (BOOL)open:(NSString *)address port:(uint16_t)port certificate:(NSData *)certificate;
- (BOOL)write:(NSData *)data;
- (NSData *)read:(NSUInteger)length;
- (NSDictionary *)headers:(NSInteger)status;
- (void)cancel;
@end

static NSString *PLNormalizeMicEndpointHost(NSString *address) {
    NSString *trimmed = [address stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet];
    if (!trimmed.length) return nil;
    BOOL wasBracketed = [trimmed hasPrefix:@"["] && [trimmed hasSuffix:@"]"];
    NSString *clean = wasBracketed
        ? [trimmed substringWithRange:NSMakeRange(1, trimmed.length - 2)]
        : [trimmed stringByTrimmingCharactersInSet:[NSCharacterSet characterSetWithCharactersInString:@"[]"]];
    if (!clean.length) return nil;
    if ([clean containsString:@":"]) {
        NSRange zoneRange = [clean rangeOfString:@"%"];
        if (zoneRange.location != NSNotFound) {
            NSString *ipPart = [clean substringToIndex:zoneRange.location];
            NSString *rawZone = [clean substringFromIndex:zoneRange.location + 1];
            NSCharacterSet *nonDigits = [NSCharacterSet decimalDigitCharacterSet].invertedSet;
            if (wasBracketed) {
                if ([rawZone hasPrefix:@"25"] && rawZone.length > 2) {
                    rawZone = [rawZone substringFromIndex:2];
                }
            } else if ([rawZone hasPrefix:@"25"] && rawZone.length > 2 &&
                       [[rawZone substringFromIndex:2] rangeOfCharacterFromSet:nonDigits].location != NSNotFound) {
                rawZone = [rawZone substringFromIndex:2];
            }
            NSString *decodedZone = [rawZone stringByRemovingPercentEncoding] ?: rawZone;
            while ([decodedZone hasPrefix:@"%"] && decodedZone.length > 1) {
                decodedZone = [decodedZone substringFromIndex:1];
            }
            return decodedZone.length ? [NSString stringWithFormat:@"%@%%%@", ipPart, decodedZone] : ipPart;
        }
    }
    return clean;
}

@implementation PLMicWire
static BOOL PLMicWait(PLMicWire *wire, dispatch_semaphore_t signal) {
    for (int i = 0; i < 20; i++) {
        if (wire.cancelled) return NO;
        if (dispatch_semaphore_wait(signal, dispatch_time(DISPATCH_TIME_NOW, 500 * NSEC_PER_MSEC)) == 0) {
            return !wire.cancelled;
        }
    }
    return NO;
}
- (BOOL)open:(NSString *)address port:(uint16_t)port certificate:(NSData *)certificate {
    self.pending = [NSMutableData data];
    NSString *endpointHost = PLNormalizeMicEndpointHost(address);
    SecIdentityRef identity = [[HttpManager new] getClientCertificate];
    if (!identity || !certificate.length || !endpointHost.length || !port) {
        if (identity) CFRelease(identity);
        return NO;
    }
    sec_identity_t local = sec_identity_create(identity);
    CFRelease(identity);
    if (!local) return NO;
    dispatch_queue_t events = dispatch_queue_create("labs.atipiu.piulink.microphone.network", DISPATCH_QUEUE_SERIAL);
    nw_parameters_t parameters = nw_parameters_create_secure_tcp(^(nw_protocol_options_t tls) {
        sec_protocol_options_t options = nw_tls_copy_sec_protocol_options(tls);
        sec_protocol_options_set_min_tls_protocol_version(options, tls_protocol_version_TLSv12);
        sec_protocol_options_set_local_identity(options, local);
        sec_protocol_options_set_verify_block(options, ^(sec_protocol_metadata_t meta, sec_trust_t trust, sec_protocol_verify_complete_t verify) {
            SecTrustRef chain = sec_trust_copy_ref(trust);
            NSArray *certificates = chain ? CFBridgingRelease(SecTrustCopyCertificateChain(chain)) : nil;
            SecCertificateRef leaf = (__bridge SecCertificateRef)certificates.firstObject;
            NSData *actual = leaf ? CFBridgingRelease(SecCertificateCopyData(leaf)) : nil;
            BOOL ok = (actual.length > 0 && [actual isEqualToData:certificate]);
            verify(ok);
            if (chain) CFRelease(chain);
        }, events);
    }, NW_PARAMETERS_DEFAULT_CONFIGURATION);
    nw_endpoint_t endpoint = nw_endpoint_create_host(endpointHost.UTF8String, [@(port).stringValue UTF8String]);
    nw_connection_t c = nw_connection_create(endpoint, parameters);
    dispatch_semaphore_t ready = dispatch_semaphore_create(0);
    __block BOOL connected = NO;
    __block BOOL signaled = NO;
    nw_connection_set_queue(c, events);
    nw_connection_set_state_changed_handler(c, ^(nw_connection_state_t state, nw_error_t error) {
        if (signaled) return;
        if (state == nw_connection_state_ready) {
            connected = YES;
            signaled = YES;
            dispatch_semaphore_signal(ready);
        } else if (state == nw_connection_state_failed ||
                   state == nw_connection_state_cancelled) {
            signaled = YES;
            dispatch_semaphore_signal(ready);
        }
    });
    @synchronized (self) {
        if (self.cancelled) {
            nw_connection_set_state_changed_handler(c, nil);
            nw_connection_cancel(c);
            return NO;
        }
        self.connection = c;
        nw_connection_start(c);
    }
    BOOL ok = PLMicWait(self, ready) && connected && !self.cancelled;
    nw_connection_set_state_changed_handler(c, nil);
    if (!ok) {
        [self cancel];
    }
    return ok;
}
- (void)cancel {
    nw_connection_t c = nil;
    @synchronized (self) {
        self.cancelled = YES;
        c = self.connection;
    }
    if (c) {
        nw_connection_set_state_changed_handler(c, nil);
        nw_connection_cancel(c);
    }
}
- (void)dealloc { [self cancel]; }
- (BOOL)write:(NSData *)data {
    nw_connection_t c = self.connection;
    if (!c || !data.length || self.cancelled) return NO;
    dispatch_semaphore_t sent = dispatch_semaphore_create(0);
    NSMutableDictionary *box = [NSMutableDictionary dictionary];
    // NSData backs this asynchronous send even if the worker times out.
    dispatch_data_t bytes = dispatch_data_create(data.bytes, data.length, dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{ (void)data; });
    nw_connection_send(c, bytes, NW_CONNECTION_DEFAULT_MESSAGE_CONTEXT, false, ^(nw_error_t error) {
        @synchronized (box) {
            box[@"ok"] = @(error == nil);
        }
        dispatch_semaphore_signal(sent);
    });
    if (!PLMicWait(self, sent)) return NO;
    @synchronized (box) {
        return [box[@"ok"] boolValue];
    }
}
- (NSData *)chunkUntil:(dispatch_time_t)deadline {
    nw_connection_t c = self.connection;
    if (!c || self.cancelled) return nil;
    dispatch_semaphore_t received = dispatch_semaphore_create(0);
    NSMutableDictionary *box = [NSMutableDictionary dictionary];
    nw_connection_receive(c, 1, 4096, ^(dispatch_data_t content, nw_content_context_t context, bool complete, nw_error_t error) {
        NSData *copied = nil;
        if (content && !error) {
            const void *bytes = NULL; size_t size = 0;
            dispatch_data_t map = dispatch_data_create_map(content, &bytes, &size);
            if (map && size) copied = [NSData dataWithBytes:bytes length:size];
        }
        @synchronized (box) {
            if (copied) box[@"data"] = copied;
        }
        dispatch_semaphore_signal(received);
    });
    while (!self.cancelled) {
        dispatch_time_t slice = dispatch_time(DISPATCH_TIME_NOW, 250 * NSEC_PER_MSEC);
        dispatch_time_t waitUntil = slice < deadline ? slice : deadline;
        if (dispatch_semaphore_wait(received, waitUntil) == 0) {
            if (self.cancelled) return nil;
            @synchronized (box) {
                return box[@"data"];
            }
        }
        if (waitUntil == deadline) break;
    }
    return nil;
}
- (NSData *)read:(NSUInteger)n {
    dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC);
    while (self.pending.length < n) {
        NSData *chunk = [self chunkUntil:deadline];
        if (!chunk.length) return nil;
        [self.pending appendData:chunk];
    }
    NSData *data = [self.pending subdataWithRange:NSMakeRange(0, n)];
    [self.pending replaceBytesInRange:NSMakeRange(0, n) withBytes:NULL length:0];
    return data;
}
- (NSDictionary *)headers:(NSInteger)status {
    NSData *end = [@"\r\n\r\n" dataUsingEncoding:NSASCIIStringEncoding];
    // USB/IP may enumerate its input endpoint before accepting the upgrade.
    dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, (status == 101 ? 25 : 5) * NSEC_PER_SEC);
    while (self.pending.length <= 8192) {
        NSRange range = [self.pending rangeOfData:end options:0 range:NSMakeRange(0, self.pending.length)];
        if (range.location == NSNotFound) {
            NSData *chunk = [self chunkUntil:deadline];
            if (!chunk.length) return nil;
            [self.pending appendData:chunk];
            continue;
        }
        NSString *raw = [[NSString alloc] initWithData:[self read:NSMaxRange(range)] encoding:NSASCIIStringEncoding];
        NSArray *lines = [raw componentsSeparatedByString:@"\r\n"];
        if (![lines.firstObject hasPrefix:[NSString stringWithFormat:@"HTTP/1.1 %ld ", (long)status]]) return nil;
        NSMutableDictionary *result = [NSMutableDictionary dictionary];
        for (NSString *line in [lines subarrayWithRange:NSMakeRange(1, lines.count - 1)]) {
            NSRange colon = [line rangeOfString:@":"];
            if (!line.length) continue;
            if (!colon.length) return nil;
            NSString *key = [[line substringToIndex:colon.location] lowercaseString];
            if (result[key]) return nil;
            result[key] = [[line substringFromIndex:NSMaxRange(colon)] stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet];
        }
        return result;
    }
    return nil;
}
@end

@interface PLMicCapture : NSObject
@property (atomic) BOOL cancelled;
@property (nonatomic, strong) PLMicWire *wire;
@property (atomic, strong) PLMicWire *probe;
- (BOOL)start;
- (BOOL)restartAudioQueue;
- (void)stop;
- (NSData *)takeFrame;
@end

@implementation PLMicCapture {
    NSCondition *_condition;
    NSObject *_audioLock;
    NSMutableData *_pcm;
    AudioQueueRef _audio;
    BOOL _started;
    NSString *_category, *_mode;
    AVAudioSessionCategoryOptions _options;
}
- (instancetype)init {
    if ((self = [super init])) { _condition = [NSCondition new]; _audioLock = [NSObject new]; _pcm = [NSMutableData data]; _wire = [PLMicWire new]; }
    return self;
}
- (void)enqueueBytes:(const void *)bytes count:(UInt32)count {
    [_condition lock];
    if (!self.cancelled && _pcm.length + count <= 640 * 12) {
        [_pcm appendBytes:bytes length:count]; [_condition signal];
    }
    [_condition unlock];
}
static void PLMicInput(void *context, AudioQueueRef queue, AudioQueueBufferRef buffer,
                       const AudioTimeStamp *stamp, UInt32 packets, const AudioStreamPacketDescription *descriptions) {
    PLMicCapture *capture = (__bridge PLMicCapture *)context;
    if (capture.cancelled) return;
    [capture enqueueBytes:buffer->mAudioData count:buffer->mAudioDataByteSize];
    AudioQueueEnqueueBuffer(queue, buffer, 0, NULL);
}
- (BOOL)configureAudioSession {
    AVAudioSession *session = AVAudioSession.sharedInstance;
    // Keep streaming playback active while requesting the input route. Only restore
    // this category if it is still the category we installed.
    AVAudioSessionCategoryOptions options = AVAudioSessionCategoryOptionDefaultToSpeaker |
        AVAudioSessionCategoryOptionAllowBluetoothA2DP | AVAudioSessionCategoryOptionMixWithOthers;
    // Retain A2DP for playback and use the device input. Enabling HFP here
    // forces even stereo-only playback into the lower-bandwidth call profile.
    if (![session setCategory:AVAudioSessionCategoryPlayAndRecord mode:AVAudioSessionModeDefault options:options error:nil])
        return NO;
    return [session setActive:YES error:nil];
}
- (BOOL)openAudioQueueLocked {
    AudioStreamBasicDescription format = {.mSampleRate = 16000, .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked, .mBytesPerPacket = 2,
        .mFramesPerPacket = 1, .mBytesPerFrame = 2, .mChannelsPerFrame = 1, .mBitsPerChannel = 16};
    if (AudioQueueNewInput(&format, PLMicInput, (__bridge void *)self, NULL, NULL, 0, &_audio) != noErr) return NO;
    for (unsigned i = 0; i < 4; i++) {
        AudioQueueBufferRef buffer = NULL;
        if (AudioQueueAllocateBuffer(_audio, 640, &buffer) != noErr ||
            AudioQueueEnqueueBuffer(_audio, buffer, 0, NULL) != noErr) {
            AudioQueueDispose(_audio, true); _audio = NULL;
            return NO;
        }
    }
    if (AudioQueueStart(_audio, NULL) != noErr) {
        AudioQueueDispose(_audio, true); _audio = NULL;
        return NO;
    }
    return YES;
}
- (BOOL)start {
    @synchronized (_audioLock) {
        if (self.cancelled) return NO;
        AVAudioSession *session = AVAudioSession.sharedInstance;
        _category = session.category; _mode = session.mode; _options = session.categoryOptions;
        if (![self configureAudioSession]) {
            _category = nil; return NO;
        }
        if (![self openAudioQueueLocked]) return NO;
        _started = YES;
        return YES;
    }
}
- (BOOL)restartAudioQueue {
    @synchronized (_audioLock) {
        if (self.cancelled || !_started) return NO;
        if (_audio) {
            AudioQueueRef oldQueue = _audio;
            _audio = NULL;
            AudioQueueStop(oldQueue, true);
            AudioQueueDispose(oldQueue, true);
        }
        if (self.cancelled) return NO;
        if (![self configureAudioSession]) return NO;
        return [self openAudioQueueLocked];
    }
}
- (NSData *)takeFrame {
    [_condition lock];
    NSDate *until = [NSDate dateWithTimeIntervalSinceNow:4];
    while (_pcm.length < 640 && !self.cancelled) if (![_condition waitUntilDate:until]) break;
    NSData *frame = nil;
    if (_pcm.length >= 640 && !self.cancelled) {
        frame = [_pcm subdataWithRange:NSMakeRange(0, 640)];
        [_pcm replaceBytesInRange:NSMakeRange(0, 640) withBytes:NULL length:0];
    }
    [_condition unlock];
    return frame;
}
- (void)stop {
    self.cancelled = YES;
    [self.probe cancel];
    [self.wire cancel];
    [_condition lock]; [_pcm setLength:0]; [_condition broadcast]; [_condition unlock];
    @synchronized (_audioLock) {
        _started = NO;
        if (_audio) { AudioQueueStop(_audio, true); AudioQueueDispose(_audio, true); _audio = NULL; }
        AVAudioSession *session = AVAudioSession.sharedInstance;
        if (_category && [session.category isEqualToString:AVAudioSessionCategoryPlayAndRecord])
            [session setCategory:_category mode:_mode options:_options error:nil];
        _category = nil;
    }
}
- (void)dealloc {
    self.cancelled = YES;
    if (_audio) {
        AudioQueueStop(_audio, true);
        AudioQueueDispose(_audio, true);
        _audio = NULL;
    }
}
@end

@interface PLSessionMicrophone ()
@property(nonatomic, copy) NSString *detail;
@property(nonatomic, copy) void (^refresh)(void);
@property(atomic) BOOL inBackground;
@end

@implementation PLSessionMicrophone {
    NSString *_address, *_lease;
    NSData *_certificate;
    uint16_t _port;
    PLMicCapture *_current;
    dispatch_queue_t _worker;
    NSUInteger _routeChangeGeneration;
}
- (instancetype)initWithAddress:(NSString *)address port:(uint16_t)port certificate:(NSData *)cert lease:(NSString *)lease {
    if (!address.length || !port || !cert.length || ![[NSUUID alloc] initWithUUIDString:lease]) return nil;
    if ((self = [super init])) {
        _address = [address copy]; _port = port; _certificate = [cert copy]; _lease = [lease copy];
        _worker = dispatch_queue_create("labs.atipiu.piulink.microphone.frames", DISPATCH_QUEUE_SERIAL);
        _detail = @"共享本机麦克风";
        _inBackground = [NSThread isMainThread] && (UIApplication.sharedApplication.applicationState == UIApplicationStateBackground);
        [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(background:)
            name:UIApplicationDidEnterBackgroundNotification object:nil];
        [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(foreground:)
            name:UIApplicationWillEnterForegroundNotification object:nil];
        [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(interruption:)
            name:AVAudioSessionInterruptionNotification object:nil];
        [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(routeChanged:)
            name:AVAudioSessionRouteChangeNotification object:nil];
        [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(mediaServicesReset:)
            name:AVAudioSessionMediaServicesWereResetNotification object:nil];
    }
    return self;
}
- (void)dealloc {
    [NSNotificationCenter.defaultCenter removeObserver:self];
    PLMicCapture *capture = _current;
    _current = nil;
    [capture stop];
}
- (BOOL)busy { return _current != nil; }
- (void)background:(NSNotification *)note { self.inBackground = YES; [self stop]; }
- (void)foreground:(NSNotification *)note { (void)note; self.inBackground = NO; }
- (void)interruption:(NSNotification *)note {
    if ([note.userInfo[AVAudioSessionInterruptionTypeKey] unsignedIntegerValue] == AVAudioSessionInterruptionTypeBegan)
        [self background:note];
}
- (void)restartCurrentCapture {
    dispatch_async(dispatch_get_main_queue(), ^{
        PLMicCapture *capture = self->_current;
        if (!capture || capture.cancelled) return;
        NSUInteger generation = ++self->_routeChangeGeneration;
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 250 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
            if (generation != self->_routeChangeGeneration || capture != self->_current || capture.cancelled) return;
            dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
                [capture restartAudioQueue];
            });
        });
    });
}
- (void)routeChanged:(NSNotification *)note {
    NSUInteger reason = [note.userInfo[AVAudioSessionRouteChangeReasonKey] unsignedIntegerValue];
    switch (reason) {
        case AVAudioSessionRouteChangeReasonNewDeviceAvailable:
        case AVAudioSessionRouteChangeReasonOldDeviceUnavailable:
        case AVAudioSessionRouteChangeReasonOverride:
        case AVAudioSessionRouteChangeReasonWakeFromSleep:
        case AVAudioSessionRouteChangeReasonNoSuitableRouteForCategory:
        case AVAudioSessionRouteChangeReasonRouteConfigurationChange:
            [self restartCurrentCapture];
            break;
        default:
            break;
    }
}
- (void)mediaServicesReset:(NSNotification *)note {
    [self restartCurrentCapture];
}
- (void)finish:(PLMicCapture *)capture message:(NSString *)message {
    if (capture != _current) return;
    [capture stop]; _current = nil; self.detail = message;
    if (self.refresh) self.refresh();
}
- (void)stop {
    if (![NSThread isMainThread]) { dispatch_async(dispatch_get_main_queue(), ^{ [self stop]; }); return; }
    if (_current) [self finish:_current message:@"共享本机麦克风"];
}
- (void)queryViewportCaret:(void (^)(BOOL hasCaret, CGPoint normalizedCaret))completion {
    if (!completion) return;
    if (!_lease.length || !_address.length || !_port || !_certificate.length) {
        dispatch_async(dispatch_get_main_queue(), ^{ completion(NO, CGPointZero); });
        return;
    }
    NSString *address = _address;
    uint16_t port = _port;
    NSData *certificate = _certificate;
    NSString *lease = _lease;
    NSString *hostHeader = [self hostHeader];
    dispatch_async(_worker, ^{
        BOOL hasCaret = NO;
        CGPoint caret = CGPointZero;
        PLMicWire *wire = [PLMicWire new];
        if ([wire open:address port:port certificate:certificate]) {
            NSData *body = [NSJSONSerialization dataWithJSONObject:@{@"sessionId":lease, @"action":@"viewportCaret"} options:0 error:nil];
            NSString *head = [NSString stringWithFormat:@"POST /v1/displays/input-status HTTP/1.1\r\nHost: %@\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: %lu\r\n\r\n", hostHeader, (unsigned long)body.length];
            NSMutableData *request = [[head dataUsingEncoding:NSUTF8StringEncoding] mutableCopy];
            [request appendData:body];
            if ([wire write:request]) {
                NSDictionary *headers = [wire headers:200];
                NSInteger size = [headers[@"content-length"] integerValue];
                if (size > 0 && size <= 8192) {
                    NSData *data = [wire read:size];
                    NSDictionary *resp = data ? [NSJSONSerialization JSONObjectWithData:data options:0 error:nil] : nil;
                    NSDictionary *pt = [resp isKindOfClass:NSDictionary.class] ? resp[@"caret"] : nil;
                    if ([pt isKindOfClass:NSDictionary.class] && [pt[@"x"] isKindOfClass:NSNumber.class] && [pt[@"y"] isKindOfClass:NSNumber.class]) {
                        double cx = [pt[@"x"] doubleValue];
                        double cy = [pt[@"y"] doubleValue];
                        if (isfinite(cx) && isfinite(cy)) {
                            hasCaret = YES;
                            caret = CGPointMake(MAX(0.0, MIN(1.0, cx)), MAX(0.0, MIN(1.0, cy)));
                        }
                    }
                }
            }
        }
        [wire cancel];
        dispatch_async(dispatch_get_main_queue(), ^{ completion(hasCaret, caret); });
    });
}
- (NSString *)hostHeader {
    if ([_address containsString:@":"]) {
        BOOL wasBracketed = [_address hasPrefix:@"["] && [_address hasSuffix:@"]"];
        NSString *clean = [_address stringByTrimmingCharactersInSet:[NSCharacterSet characterSetWithCharactersInString:@"[]"]];
        NSRange zoneRange = [clean rangeOfString:@"%"];
        if (zoneRange.location != NSNotFound) {
            NSString *ipPart = [clean substringToIndex:zoneRange.location];
            NSString *rawZone = [clean substringFromIndex:zoneRange.location + 1];
            // Only strip a single URL-encoded "%25" when the address was bracketed (RFC 6874)
            // or when "25" is followed by a non-digit zone name (e.g. "25en0").
            // Preserve literal numeric zone IDs like "%25" or "%250".
            NSCharacterSet *nonDigits = [NSCharacterSet decimalDigitCharacterSet].invertedSet;
            if (wasBracketed) {
                if ([rawZone hasPrefix:@"25"] && rawZone.length > 2) {
                    rawZone = [rawZone substringFromIndex:2];
                }
            } else if ([rawZone hasPrefix:@"25"] && rawZone.length > 2 &&
                       [[rawZone substringFromIndex:2] rangeOfCharacterFromSet:nonDigits].location != NSNotFound) {
                rawZone = [rawZone substringFromIndex:2];
            }
            NSString *decodedZone = [rawZone stringByRemovingPercentEncoding] ?: rawZone;
            while ([decodedZone hasPrefix:@"%"] && decodedZone.length > 1) {
                decodedZone = [decodedZone substringFromIndex:1];
            }
            NSString *encodedZone = [decodedZone stringByAddingPercentEncodingWithAllowedCharacters:NSCharacterSet.URLHostAllowedCharacterSet] ?: decodedZone;
            return [NSString stringWithFormat:@"[%@%%25%@]:%u", ipPart, encodedZone, _port];
        }
        return [NSString stringWithFormat:@"[%@]:%u", clean, _port];
    }
    NSURLComponents *comp = [NSURLComponents new];
    comp.host = _address;
    comp.port = @(_port);
    if (comp.percentEncodedHost.length) {
        return [NSString stringWithFormat:@"%@:%u", comp.percentEncodedHost, _port];
    }
    return [NSString stringWithFormat:@"%@:%u", _address, _port];
}
- (NSArray *)backends:(PLMicWire *)wire {
    if (![wire open:_address port:_port certificate:_certificate]) return nil;
    NSData *body = [NSJSONSerialization dataWithJSONObject:@{@"sessionId":_lease, @"action":@"virtualMicrophoneUse", @"capabilitiesOnly":@YES} options:0 error:nil];
    NSString *head = [NSString stringWithFormat:@"POST /v1/displays/input-status HTTP/1.1\r\nHost: %@\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: %lu\r\n\r\n",[self hostHeader], (unsigned long)body.length];
    NSMutableData *request = [[head dataUsingEncoding:NSUTF8StringEncoding] mutableCopy];
    [request appendData:body];
    if (![wire write:request]) return nil;
    NSDictionary *headers = [wire headers:200];
    NSInteger size = [headers[@"content-length"] integerValue];
    if (size <= 0 || size > 8192) return nil;
    NSData *data = [wire read:size];
    NSDictionary *caps = data ? [NSJSONSerialization JSONObjectWithData:data options:0 error:nil] : nil;
    if (![caps isKindOfClass:NSDictionary.class] || ![caps[@"supported"] isEqual:@YES]) return nil;
    NSMutableArray *modes = [NSMutableArray arrayWithObject:@"auto"];
    NSArray *found = caps[@"backends"];
    if ([found isKindOfClass:NSArray.class]) for (NSString *mode in @[@"usbip",@"wasapi"]) if ([found containsObject:mode]) [modes addObject:mode];
    return modes;
}
- (NSString *)upgrade:(PLMicWire *)wire backend:(NSString *)backend {
    if (![wire open:_address port:_port certificate:_certificate]) return nil;
    NSString *selection = [backend isEqual:@"auto"] ? @"" : [NSString stringWithFormat:@"X-PiuLink-Microphone-Backend: %@\r\n", backend];
    NSString *request = [NSString stringWithFormat:@"GET /v1/microphone HTTP/1.1\r\nHost: %@\r\nConnection: Upgrade\r\nUpgrade: piulink-microphone-v1\r\nX-PiuLink-Session: %@\r\n%@\r\n", [self hostHeader], _lease, selection];
    if (![wire write:[request dataUsingEncoding:NSUTF8StringEncoding]]) return nil;
    NSDictionary *headers = [wire headers:101];
    BOOL hasUpgradeConnection = NO;
    for (NSString *tok in [[headers[@"connection"] lowercaseString] componentsSeparatedByString:@","]) {
        if ([[tok stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceCharacterSet] isEqualToString:@"upgrade"]) {
            hasUpgradeConnection = YES;
            break;
        }
    }
    if (![headers[@"upgrade"] isEqual:@"piulink-microphone-v1"] || !hasUpgradeConnection ||
        (![backend isEqual:@"auto"] && ![headers[@"x-piulink-microphone-backend"] isEqual:backend])) return nil;
    NSData *name = [[NSData alloc] initWithBase64EncodedString:headers[@"x-piulink-input"] ?: @"" options:0];
    if (!name.length) return nil;
    NSString *device = [[NSString alloc] initWithData:name encoding:NSUTF8StringEncoding];
    if (!device.length || device.length > 256 || [device rangeOfCharacterFromSet:NSCharacterSet.controlCharacterSet].location != NSNotFound) return nil;
    return device;
}
- (void)run:(PLMicCapture *)capture backend:(NSString *)backend {
    if ([NSThread isMainThread]) {
        self.inBackground = (UIApplication.sharedApplication.applicationState == UIApplicationStateBackground);
    }
    dispatch_async(_worker, ^{
        if (capture.cancelled || self.inBackground) return;
        NSString *device = [self upgrade:capture.wire backend:backend];
        if (capture.cancelled) return;
        BOOL permitted = (AVAudioSession.sharedInstance.recordPermission == AVAudioSessionRecordPermissionGranted);
        BOOL recording = (device.length > 0 && permitted && !self.inBackground && !capture.cancelled) ? [capture start] : NO;
        if (!recording || capture.cancelled) {
            [capture stop];
            NSString *failMsg = device.length > 0 ? @"无法启动录音，点按重试" : @"主机未接受所选麦克风，点按重试";
            dispatch_async(dispatch_get_main_queue(), ^{
                [self finish:capture message:failMsg];
            });
            return;
        }
        unsigned untilAck = 1;
        BOOL first = YES;
        while (!capture.cancelled) {
            NSData *frame = [capture takeFrame];
            if (!frame || ![capture.wire write:frame]) break;
            if (--untilAck == 0) {
                NSData *ack = [capture.wire read:1];
                if (ack.length != 1 || *(const uint8_t *)ack.bytes != 1) break;
                if (first) {
                    first = NO;
                    dispatch_async(dispatch_get_main_queue(), ^{
                        if (capture == self->_current) {
                            self.detail = [NSString stringWithFormat:@"停止共享 · %@", device];
                            if (self.refresh) self.refresh();
                        }
                    });
                }
                untilAck = 5;
            }
        }
        dispatch_async(dispatch_get_main_queue(), ^{ [self finish:capture message:@"麦克风共享已结束，点按重试"]; });
    });
}
- (void)chooseFrom:(UIViewController *)owner source:(UIView *)source refresh:(void (^)(void))refresh {
    self.refresh = refresh;
    if (_current) { [self stop]; return; }
    PLMicCapture *capture = [PLMicCapture new]; _current = capture;
    self.detail = @"正在核对主机麦克风，点按取消";
    if (refresh) refresh();
    __weak UIViewController *presenter = owner;
    dispatch_async(_worker, ^{
        PLMicWire *probe = [PLMicWire new];
        capture.probe = probe;
        if (capture.cancelled) return;
        NSArray *backends = [self backends:probe];
        [probe cancel];
        capture.probe = nil;
        dispatch_async(dispatch_get_main_queue(), ^{
            UIViewController *vc = presenter;
            if (capture != self->_current) return;
            if (!backends.count || !vc.viewIfLoaded.window) {
                [self finish:capture message:@"主机未确认麦克风，点按重试"]; return;
            }
            UIViewController *targetVC = vc;
            while (targetVC.presentedViewController && !targetVC.presentedViewController.isBeingDismissed) {
                targetVC = targetVC.presentedViewController;
            }
            NSString *preferredBackend = PLHostDeviceMode(self.hostUUID, @"hostMicBackend")
                ?: [NSUserDefaults.standardUserDefaults stringForKey:@"PiuLink.HostMicBackend"];
            if (([preferredBackend isEqualToString:@"wasapi"] || [preferredBackend isEqualToString:@"usbip"]) &&
                [backends containsObject:preferredBackend]) {
                [AVAudioSession.sharedInstance requestRecordPermission:^(BOOL granted) {
                    dispatch_async(dispatch_get_main_queue(), ^{
                        if (capture != self->_current) return;
                        if (!granted) { [self finish:capture message:@"麦克风权限已关闭，可在系统设置中开启"]; return; }
                        self.detail = @"等待主机确认音频，点按取消"; if (refresh) refresh();
                        [self run:capture backend:preferredBackend];
                    });
                }];
                return;
            }
            NSDictionary *titles = @{@"auto":@"主机默认", @"wasapi":@"Windows 虚拟音频", @"usbip":@"USB/IP 麦克风"};
            UIAlertController *sheet = [UIAlertController alertControllerWithTitle:@"将本机麦克风共享给主机"
                message:@"停止共享或退出串流时将关闭录音。" preferredStyle:UIAlertControllerStyleAlert];
            for (NSString *mode in backends) {
                BOOL isPreferred = ([preferredBackend isEqualToString:@"host"] || !preferredBackend.length)
                    ? [mode isEqualToString:@"auto"]
                    : [mode isEqualToString:preferredBackend];
                NSString *label = isPreferred ? [titles[mode] stringByAppendingString:@" ✓"] : titles[mode];
                [sheet addAction:[UIAlertAction actionWithTitle:label style:UIAlertActionStyleDefault handler:^(UIAlertAction *action) {
                    if (capture != self->_current) return;
                    [AVAudioSession.sharedInstance requestRecordPermission:^(BOOL granted) {
                        dispatch_async(dispatch_get_main_queue(), ^{
                            if (capture != self->_current) return;
                            if (!granted) { [self finish:capture message:@"麦克风权限已关闭，可在系统设置中开启"]; return; }
                            self.detail = @"等待主机确认音频，点按取消"; if (refresh) refresh();
                            [self run:capture backend:mode];
                        });
                    }];
                }]];
            }
            [sheet addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:^(UIAlertAction *action) { [self stop]; }]];
            if (targetVC.presentedViewController && targetVC.presentedViewController.isBeingDismissed) {
                dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(0.3 * NSEC_PER_SEC)), dispatch_get_main_queue(), ^{
                    if (capture != self->_current) return;
                    UIViewController *hostVC = vc;
                    while (hostVC.presentedViewController && !hostVC.presentedViewController.isBeingDismissed) {
                        hostVC = hostVC.presentedViewController;
                    }
                    if (!hostVC.viewIfLoaded.window || hostVC.presentedViewController) {
                        [self finish:capture message:@"主机未确认麦克风，点按重试"]; return;
                    }
                    [hostVC presentViewController:sheet animated:YES completion:nil];
                });
            } else {
                [targetVC presentViewController:sheet animated:YES completion:nil];
            }
        });
    });
}
@end
