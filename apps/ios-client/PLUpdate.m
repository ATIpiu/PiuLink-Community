#import "PLUpdate.h"

#ifdef PIULINK_APP_STORE

void PLCheckUpdate(UIViewController *owner) {
    (void)owner;
}

#else

#import "PLMobileBridge.h"
#import "PLAndroidTheme.h"
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <objc/runtime.h>

static char PLReleaseUpdateAssociationKey;

static BOOL PLViewControllerHierarchyContainsStream(UIViewController *vc, Class streamClass) {
    if (!vc || !streamClass) return NO;
    if ([vc isKindOfClass:streamClass]) return YES;
    if ([vc isKindOfClass:UINavigationController.class]) {
        for (UIViewController *child in ((UINavigationController *)vc).viewControllers) {
            if (PLViewControllerHierarchyContainsStream(child, streamClass)) return YES;
        }
    }
    for (UIViewController *child in vc.childViewControllers) {
        if (PLViewControllerHierarchyContainsStream(child, streamClass)) return YES;
    }
    if (vc.presentedViewController && !vc.presentedViewController.isBeingDismissed) {
        if (PLViewControllerHierarchyContainsStream(vc.presentedViewController, streamClass)) return YES;
    }
    return NO;
}

static BOOL PLIsStreamSessionCurrentlyActive(UIViewController *owner) {
    Class streamClass = NSClassFromString(@"StreamFrameViewController");
    if (!streamClass) return NO;
    UIWindow *win = owner.viewIfLoaded.window;
    if (win.rootViewController && PLViewControllerHierarchyContainsStream(win.rootViewController, streamClass)) {
        return YES;
    }
    if (@available(iOS 13.0, *)) {
        for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
            if (![scene isKindOfClass:UIWindowScene.class]) continue;
            for (UIWindow *sceneWin in ((UIWindowScene *)scene).windows) {
                if (sceneWin.rootViewController &&
                    PLViewControllerHierarchyContainsStream(sceneWin.rootViewController, streamClass)) {
                    return YES;
                }
            }
        }
    }
    return PLViewControllerHierarchyContainsStream(owner, streamClass);
}

@interface PLReleaseUpdate : NSObject <UIDocumentPickerDelegate>
@property(nonatomic, weak) UIViewController *owner;
@property(nonatomic, copy) NSString *version;
@property(nonatomic, copy) NSString *confirmedVersion;
@property(nonatomic, copy) NSString *confirmedSha256;
@property(nonatomic, assign) BOOL inFlight;
@property(nonatomic, strong) NSURL *pendingShareURL;
@property(nonatomic, copy) NSString *pendingMessage;
@property(nonatomic, assign) NSInteger presentRetryCount;
@end

@implementation PLReleaseUpdate
- (void)releaseOwnerBinding {
    self.inFlight = NO;
    self.pendingShareURL = nil;
    self.pendingMessage = nil;
    self.presentRetryCount = 0;
    UIViewController *owner = self.owner;
    if (owner && objc_getAssociatedObject(owner, &PLReleaseUpdateAssociationKey) == self) {
        objc_setAssociatedObject(owner, &PLReleaseUpdateAssociationKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    }
}
- (UIViewController *)topPresenter {
    UIViewController *presenter = self.owner;
    if (!presenter.viewIfLoaded.window) return nil;
    if (PLIsStreamSessionCurrentlyActive(presenter)) return nil;
    while (presenter.presentedViewController && !presenter.presentedViewController.isBeingDismissed) {
        presenter = presenter.presentedViewController;
    }
    if (PLIsStreamSessionCurrentlyActive(presenter)) return nil;
    return presenter;
}
- (void)presentControllerWhenReady:(UIViewController *)vc configurePopover:(BOOL)configurePopover {
    [self presentControllerWhenReady:vc configurePopover:configurePopover keepBinding:NO];
}
- (void)presentControllerWhenReady:(UIViewController *)vc configurePopover:(BOOL)configurePopover keepBinding:(BOOL)keepBinding {
    UIViewController *owner = self.owner;
    if (!owner.viewIfLoaded.window || PLIsStreamSessionCurrentlyActive(owner)) {
        [self releaseOwnerBinding];
        return;
    }
    UIViewController *presenter = [self topPresenter];
    UIViewController *transitioning = presenter.presentedViewController;
    if (!transitioning && (presenter.isBeingPresented || presenter.isBeingDismissed)) {
        transitioning = presenter;
    }
    if (transitioning && self.presentRetryCount < 8) {
        self.presentRetryCount += 1;
        __weak typeof(self) weakSelf = self;
        void (^retry)(void) = ^{
            dispatch_async(dispatch_get_main_queue(), ^{
                __strong typeof(weakSelf) strongSelf = weakSelf;
                if (!strongSelf) return;
                [strongSelf presentControllerWhenReady:vc configurePopover:configurePopover keepBinding:keepBinding];
            });
        };
        id<UIViewControllerTransitionCoordinator> coordinator = transitioning.transitionCoordinator;
        if (coordinator && [coordinator animateAlongsideTransition:nil completion:^(__unused id<UIViewControllerTransitionCoordinatorContext> context) { retry(); }]) {
            return;
        }
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(0.25 * NSEC_PER_SEC)), dispatch_get_main_queue(), retry);
        return;
    }
    if (!presenter || transitioning) {
        [self releaseOwnerBinding];
        return;
    }
    if (configurePopover) {
        vc.popoverPresentationController.sourceView = presenter.view;
        vc.popoverPresentationController.sourceRect = CGRectMake(CGRectGetMidX(presenter.view.bounds), CGRectGetMidY(presenter.view.bounds), 1, 1);
    }
    self.presentRetryCount = 0;
    if (!keepBinding) [self releaseOwnerBinding];
    [presenter presentViewController:vc animated:YES completion:nil];
    if (keepBinding && !vc.presentingViewController) [self releaseOwnerBinding];
}
- (void)presentShareURL:(NSURL *)file {
    self.pendingShareURL = file;
    self.pendingMessage = nil;
    UIActivityViewController *share = [[UIActivityViewController alloc] initWithActivityItems:@[file] applicationActivities:nil];
    [self presentControllerWhenReady:share configurePopover:YES];
}
- (void)message:(NSString *)text {
    self.pendingMessage = text;
    self.pendingShareURL = nil;
    UIAlertController *a = [UIAlertController alertControllerWithTitle:PLClientText(@"Software Update", @"软件更新")
                                                               message:text
                                                        preferredStyle:UIAlertControllerStyleAlert];
    [a addAction:[UIAlertAction actionWithTitle:PLClientText(@"OK", @"好") style:UIAlertActionStyleDefault handler:nil]];
    [self presentControllerWhenReady:a configurePopover:NO];
}
- (void)prepare:(NSURL *)seed {
    NSURL *cache = [[[NSFileManager defaultManager] URLsForDirectory:NSCachesDirectory inDomains:NSUserDomainMask].firstObject URLByAppendingPathComponent:@"PiuLinkUpdates"];
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
        BOOL scoped = seed && [seed startAccessingSecurityScopedResource];
        __block NSError *error = nil;
        __block NSString *json = nil;
        @try {
            if (seed) {
                NSFileCoordinator *coordinator = [[NSFileCoordinator alloc] initWithFilePresenter:nil];
                NSError *coordError = nil;
                [coordinator coordinateReadingItemAtURL:seed options:0 error:&coordError byAccessor:^(NSURL *readableURL) {
                    json = MobilePrepareConfirmedUpdate(@"ios-client", self.version, cache.path, readableURL.path ?: @"",
                        self.confirmedVersion, self.confirmedSha256, &error);
                }];
                if (!json && !error && coordError) error = coordError;
            } else {
                json = MobilePrepareConfirmedUpdate(@"ios-client", self.version, cache.path, @"",
                    self.confirmedVersion, self.confirmedSha256, &error);
            }
        } @finally {
            if (scoped) [seed stopAccessingSecurityScopedResource];
        }
        NSError *jsonError = nil;
        id parsed = json ? [NSJSONSerialization JSONObjectWithData:[json dataUsingEncoding:NSUTF8StringEncoding] options:0 error:&jsonError] : nil;
        if (jsonError) {
            NSLog(@"PiuLink PLUpdate prepare JSON parse error: %@", jsonError);
            if (!error) error = jsonError;
        }
        NSDictionary *result = [parsed isKindOfClass:NSDictionary.class] ? parsed : nil;
        dispatch_async(dispatch_get_main_queue(), ^{
            self.inFlight = NO;
            NSString *path = [result[@"path"] isKindOfClass:NSString.class] ? result[@"path"] : nil;
            if (!path.length) { [self message:error.localizedDescription ?: @"无法准备 IPA。"]; return; }
            NSURL *file = [NSURL fileURLWithPath:path];
            [self presentShareURL:file];
        });
    });
}
- (void)documentPicker:(UIDocumentPickerViewController *)controller didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    NSURL *seed = urls.firstObject;
    void (^begin)(void) = ^{
        if (seed) [self prepare:seed];
        else [self releaseOwnerBinding];
    };
    id<UIViewControllerTransitionCoordinator> transition = controller.transitionCoordinator;
    if (controller.isBeingDismissed && [transition animateAlongsideTransition:nil
        completion:^(__unused id<UIViewControllerTransitionCoordinatorContext> context) { begin(); }]) return;
    if (controller.presentingViewController) [controller dismissViewControllerAnimated:YES completion:begin];
    else begin();
}
- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller {
    [self releaseOwnerBinding];
}
- (void)check {
    self.inFlight = YES;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
        NSError *error = nil;
        NSString *json = MobileCheckUpdate(@"ios-client", self.version, &error);
        NSError *jsonError = nil;
        id parsed = json && ![[json stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet] isEqualToString:@"null"]
            ? [NSJSONSerialization JSONObjectWithData:[json dataUsingEncoding:NSUTF8StringEncoding] options:0 error:&jsonError] : nil;
        if (jsonError) {
            NSLog(@"PiuLink PLUpdate check JSON parse error: %@", jsonError);
            if (!error) error = jsonError;
        }
        NSDictionary *release = [parsed isKindOfClass:NSDictionary.class] ? parsed : nil;
        if (parsed && !release && !error) {
            error = [NSError errorWithDomain:@"PLUpdate" code:1 userInfo:@{NSLocalizedDescriptionKey: @"更新清单格式无效。"}];
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            if (!release) { self.inFlight = NO; [self message:error.localizedDescription ?: @"当前已是最新版本。"]; return; }
            self.confirmedVersion = release[@"version"];
            self.confirmedSha256 = release[@"sha256"];
            NSCharacterSet *nonHex = [NSCharacterSet characterSetWithCharactersInString:@"0123456789abcdefABCDEF"].invertedSet;
            BOOL validSha = [self.confirmedSha256 isKindOfClass:NSString.class] &&
                self.confirmedSha256.length == 64 &&
                [self.confirmedSha256 rangeOfCharacterFromSet:nonHex].location == NSNotFound;
            if (![self.confirmedVersion isKindOfClass:NSString.class] || !self.confirmedVersion.length || !validSha) {
                self.inFlight = NO;
                [self message:@"更新清单缺少版本或有效的文件校验值。"];
                return;
            }
            UIViewController *presenter = [self topPresenter];
            if (!presenter) {
                [self releaseOwnerBinding];
                return;
            }
            UIAlertController *a = [UIAlertController alertControllerWithTitle:[NSString stringWithFormat:@"更新到 %@", self.confirmedVersion] message:@"选择以前下载的官方 IPA 可以节省流量。校验完成后，用现有签名工具安装。" preferredStyle:UIAlertControllerStyleAlert];
            __weak typeof(self) weakSelf = self;
            [a addAction:[UIAlertAction actionWithTitle:@"选择旧 IPA" style:UIAlertActionStyleDefault handler:^(UIAlertAction *action) {
                __strong typeof(weakSelf) strongSelf = weakSelf;
                if (!strongSelf) return;
                UIViewController *pickerPresenter = [strongSelf topPresenter];
                if (!pickerPresenter) {
                    [strongSelf releaseOwnerBinding];
                    return;
                }
                UIDocumentPickerViewController *picker = [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:@[UTTypeData] asCopy:NO];
                picker.delegate = strongSelf;
                [strongSelf presentControllerWhenReady:picker configurePopover:NO keepBinding:YES];
            }]];
            [a addAction:[UIAlertAction actionWithTitle:@"使用本机缓存下载" style:UIAlertActionStyleDefault handler:^(UIAlertAction *action) { [self prepare:nil]; }]];
            [a addAction:[UIAlertAction actionWithTitle:@"取消" style:UIAlertActionStyleCancel handler:^(UIAlertAction *action) { [self releaseOwnerBinding]; }]];
            [self presentControllerWhenReady:a configurePopover:NO keepBinding:YES];
        });
    });
}
@end

void PLCheckUpdate(UIViewController *owner) {
    if (!owner) return;
    PLReleaseUpdate *existing = objc_getAssociatedObject(owner, &PLReleaseUpdateAssociationKey);
    if (existing.inFlight) return;
    PLReleaseUpdate *update = [[PLReleaseUpdate alloc] init];
    update.owner = owner;
    update.version = [NSBundle.mainBundle objectForInfoDictionaryKey:@"CFBundleShortVersionString"];
    update.inFlight = YES;
    objc_setAssociatedObject(owner, &PLReleaseUpdateAssociationKey, update, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    [update check];
}

#endif
